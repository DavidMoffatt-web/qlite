//! The playback rules: which steps play, pause and seek ask of the player, checked against
//! a stand-in that behaves like Media Foundation's Media Session and notes any step it
//! would refuse.

mod support;

use std::time::{Duration, Instant};

use qlite::documents::media::{Caps, Event, PlayState, Speed, Step, Transport, STEP_LIMIT};
use support::media_engine::SimEngine;

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn open(e: &mut SimEngine, autoplay: bool) -> Transport {
    let mut t = Transport::new(e.caps, e.info.duration, autoplay);
    t.sync(e, Instant::now());
    t
}

/// Lets the engine's events in until nothing more happens.
fn settle(t: &mut Transport, e: &mut SimEngine) {
    for _ in 0..10 {
        t.sync(e, Instant::now());
    }
}

#[test]
fn autoplay_starts_at_once() {
    let mut e = SimEngine::new(60, true);
    let mut t = open(&mut e, true);
    assert_eq!(t.state(), PlayState::Opening);
    settle(&mut t, &mut e);
    assert_eq!(e.steps(), [Step::Start(None)]);
    assert_eq!(t.state(), PlayState::Playing);
    assert!(e.sim.borrow().playing());
}

#[test]
fn a_video_opened_without_autoplay_holds_its_first_frame() {
    let mut e = SimEngine::new(60, true);
    let mut t = open(&mut e, false);
    settle(&mut t, &mut e);
    assert_eq!(e.steps(), [Step::Speed(Speed::Still), Step::Start(Some(secs(0)))]);
    assert_eq!(e.sim.borrow().held_frame, Some(secs(0)));
    assert!(!e.sim.borrow().playing());
    assert_eq!(t.state(), PlayState::Paused);
}

#[test]
fn seeking_before_the_first_play_then_playing_really_plays() {
    // Bug: this showed Playing while the video stayed paused.
    let mut e = SimEngine::new(60, true);
    let mut t = open(&mut e, false);
    settle(&mut t, &mut e);
    t.seek(secs(5));
    settle(&mut t, &mut e);
    assert_eq!(e.sim.borrow().held_frame, Some(secs(5)), "the paused video shows the new spot");
    t.play();
    settle(&mut t, &mut e);
    assert_eq!(t.state(), PlayState::Playing);
    assert!(e.sim.borrow().playing(), "steps: {:?}", e.steps());
    assert_eq!(e.sim.borrow().clock, secs(5));
    assert!(e.broken().is_empty(), "{:?}", e.broken());
}

#[test]
fn paused_audio_only_moves_the_position_and_plays_from_there() {
    let mut e = SimEngine::new(60, false);
    let mut t = open(&mut e, false);
    settle(&mut t, &mut e);
    assert_eq!(t.state(), PlayState::Paused);
    t.seek(secs(20));
    settle(&mut t, &mut e);
    assert!(e.steps().is_empty(), "no sound while paused");
    assert_eq!(t.position(secs(0)), secs(20));
    t.play();
    settle(&mut t, &mut e);
    assert_eq!(e.steps(), [Step::Start(Some(secs(20)))]);
    assert!(e.sim.borrow().playing());
}

#[test]
fn a_paused_video_shows_the_frame_where_it_is_seeked_and_plays_on_from_there() {
    let mut e = SimEngine::new(60, true);
    let mut t = open(&mut e, true);
    settle(&mut t, &mut e);
    e.steps();
    t.pause();
    settle(&mut t, &mut e);
    assert_eq!(e.steps(), [Step::Pause]);
    t.seek(secs(30));
    settle(&mut t, &mut e);
    // Speed changes go through paused: Media Foundation refuses them while running.
    assert_eq!(e.steps(), [Step::Speed(Speed::Still), Step::Start(Some(secs(30)))]);
    assert_eq!(e.sim.borrow().held_frame, Some(secs(30)));
    t.play();
    settle(&mut t, &mut e);
    assert_eq!(e.steps(), [Step::Pause, Step::Speed(Speed::Normal), Step::Start(None)]);
    assert!(e.sim.borrow().playing());
    assert!(e.broken().is_empty(), "{:?}", e.broken());
}

#[test]
fn seeking_while_playing_keeps_playing_and_shows_the_new_spot_at_once() {
    let mut e = SimEngine::new(60, true);
    let mut t = open(&mut e, true);
    settle(&mut t, &mut e);
    e.steps();
    e.sim.borrow_mut().auto = false;
    t.seek(secs(40));
    t.sync(&mut e, Instant::now());
    assert_eq!(e.steps(), [Step::Start(Some(secs(40)))]);
    // The engine's clock hasn't caught up yet; the bar already shows the new spot.
    e.sim.borrow_mut().clock = secs(3);
    assert_eq!(t.position(secs(3)), secs(40));
    assert_eq!(t.state(), PlayState::Playing);
    e.push(Event::Started);
    t.sync(&mut e, Instant::now());
    assert_eq!(t.position(secs(41)), secs(41));
}

#[test]
fn quick_seeks_while_one_is_on_its_way_become_one_seek_to_the_last_spot() {
    let mut e = SimEngine::new(60, true);
    let mut t = open(&mut e, false);
    settle(&mut t, &mut e);
    e.steps();
    e.sim.borrow_mut().auto = false;
    t.seek(secs(1));
    t.sync(&mut e, Instant::now());
    for s in 2..=9 {
        t.seek(secs(s));
        t.sync(&mut e, Instant::now());
    }
    assert_eq!(e.steps(), [Step::Start(Some(secs(1)))], "the next start waits for the scrub");
    assert_eq!(t.position(secs(0)), secs(9));
    e.push(Event::Started);
    e.push(Event::ScrubDone);
    t.sync(&mut e, Instant::now());
    assert_eq!(e.steps(), [Step::Start(Some(secs(9)))]);
    assert!(e.broken().is_empty(), "{:?}", e.broken());
}

#[test]
fn playing_after_the_end_starts_again_from_the_beginning() {
    let mut e = SimEngine::new(60, false);
    let mut t = open(&mut e, true);
    settle(&mut t, &mut e);
    e.steps();
    e.push(Event::Ended);
    settle(&mut t, &mut e);
    assert_eq!(t.state(), PlayState::Ended);
    assert_eq!(t.position(secs(59)), secs(60));
    t.toggle();
    settle(&mut t, &mut e);
    assert_eq!(e.steps(), [Step::Start(Some(secs(0)))]);
    assert_eq!(t.state(), PlayState::Playing);
}

#[test]
fn a_seek_after_the_end_plays_from_that_spot() {
    let mut e = SimEngine::new(60, false);
    let mut t = open(&mut e, true);
    settle(&mut t, &mut e);
    e.steps();
    e.push(Event::Ended);
    settle(&mut t, &mut e);
    t.seek(secs(12));
    assert_eq!(t.state(), PlayState::Paused);
    t.toggle();
    settle(&mut t, &mut e);
    assert_eq!(e.steps(), [Step::Start(Some(secs(12)))]);
}

#[test]
fn muted_test_mode_mutes_once_set_up_and_never_starts_with_sound() {
    let mut e = SimEngine::new(60, false);
    e.caps = Caps { scrub: false, mute_first: true, sound: true };
    e.sim.borrow_mut().pending.clear(); // not set up yet
    let mut t = open(&mut e, true);
    settle(&mut t, &mut e);
    assert!(e.steps().is_empty(), "waits until it can mute");
    e.push(Event::Ready);
    settle(&mut t, &mut e);
    assert_eq!(e.steps(), [Step::Mute, Step::Start(None)]);
    assert!(e.broken().is_empty(), "{:?}", e.broken());

    let mut e = SimEngine::new(60, false);
    e.caps = Caps { scrub: false, mute_first: true, sound: true };
    e.sim.borrow_mut().refuse.push(Step::Mute);
    let mut t = open(&mut e, true);
    settle(&mut t, &mut e);
    assert!(e.steps().is_empty());
    assert!(matches!(t.state(), PlayState::Failed(_)), "{:?}", t.state());
}

#[test]
fn a_video_that_cant_be_held_still_is_paused_the_ordinary_way() {
    let mut e = SimEngine::new(60, true);
    e.sim.borrow_mut().refuse.push(Step::Speed(Speed::Still));
    let mut t = open(&mut e, false);
    settle(&mut t, &mut e);
    assert!(e.steps().is_empty());
    assert_eq!(t.state(), PlayState::Paused);
    t.play();
    settle(&mut t, &mut e);
    assert_eq!(e.steps(), [Step::Start(Some(secs(0)))]);
    assert!(e.sim.borrow().playing());
}

#[test]
fn a_step_whose_event_never_comes_is_given_up_after_a_while() {
    let mut e = SimEngine::new(60, true);
    e.sim.borrow_mut().auto = false;
    let start = Instant::now();
    let mut t = Transport::new(e.caps, e.info.duration, true);
    t.sync(&mut e, start);
    assert_eq!(e.steps(), [Step::Start(None)]);
    assert!(t.busy());
    t.pause();
    t.sync(&mut e, start + STEP_LIMIT / 2);
    assert!(e.steps().is_empty(), "waits for the start first");
    // Media Foundation did start, but its event got lost.
    e.push(Event::Started);
    t.sync(&mut e, start + STEP_LIMIT);
    assert_eq!(e.steps(), [Step::Pause]);
    t.sync(&mut e, start + STEP_LIMIT * 3);
    assert!(!t.busy());
}

#[test]
fn a_failure_stays_on_show_and_play_does_nothing() {
    let mut e = SimEngine::new(60, true);
    let mut t = open(&mut e, true);
    settle(&mut t, &mut e);
    e.steps();
    e.push(Event::Failed("Windows has no decoder".into()));
    e.push(Event::Started);
    settle(&mut t, &mut e);
    assert_eq!(t.state(), PlayState::Failed("Windows has no decoder".into()));
    t.toggle();
    t.seek(secs(3));
    settle(&mut t, &mut e);
    assert!(e.steps().is_empty());
}

#[test]
fn a_seek_is_kept_inside_the_file() {
    let mut e = SimEngine::new(10, false);
    let mut t = open(&mut e, false);
    t.seek(secs(99));
    assert_eq!(t.position(secs(0)), secs(10));
}

#[test]
fn a_quieter_volume_is_set_once_set_up_before_the_first_start() {
    let mut e = SimEngine::new(60, false);
    e.sim.borrow_mut().pending.clear(); // not set up yet
    e.sim.borrow_mut().expect_volume = Some(30);
    let mut t = Transport::new(e.caps, e.info.duration, true);
    t.set_volume(30);
    settle(&mut t, &mut e);
    assert!(e.steps().is_empty(), "waits until the volume can be set");
    e.push(Event::Ready);
    settle(&mut t, &mut e);
    assert_eq!(e.steps(), [Step::Volume(30), Step::Start(None)]);
    assert!(e.broken().is_empty(), "{:?}", e.broken());
}

#[test]
fn full_volume_starts_at_once_and_a_file_with_no_sound_is_never_given_one() {
    let mut e = SimEngine::new(60, false);
    e.sim.borrow_mut().pending.clear();
    open(&mut e, true);
    assert_eq!(e.steps(), [Step::Start(None)], "full volume needs nothing set first");

    let mut e = SimEngine::new(60, true);
    e.caps.sound = false;
    let mut t = Transport::new(e.caps, e.info.duration, true);
    t.set_volume(10);
    settle(&mut t, &mut e);
    assert_eq!(e.steps(), [Step::Start(None)]);
}

#[test]
fn a_new_volume_goes_to_the_player_at_once_even_while_a_step_waits() {
    let mut e = SimEngine::new(60, false);
    let mut t = open(&mut e, true);
    settle(&mut t, &mut e);
    e.steps();
    e.sim.borrow_mut().auto = false;
    t.pause();
    settle(&mut t, &mut e);
    assert_eq!(e.steps(), [Step::Pause]);
    assert!(t.busy(), "the pause waits for its event");
    t.set_volume(55);
    t.sync(&mut e, Instant::now());
    assert_eq!(e.steps(), [Step::Volume(55)]);
    t.set_volume(55);
    settle(&mut t, &mut e);
    assert!(e.steps().is_empty(), "the same volume isn't sent twice");
}

#[test]
fn a_refused_volume_never_stops_playback() {
    let mut e = SimEngine::new(60, false);
    e.sim.borrow_mut().refuse.push(Step::Volume(20));
    let mut t = Transport::new(e.caps, e.info.duration, true);
    t.set_volume(20);
    settle(&mut t, &mut e);
    assert_eq!(e.steps(), [Step::Start(None)]);
    assert_eq!(t.state(), PlayState::Playing);
}
