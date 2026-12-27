//! The preview key: parsed from the settings file, matched against key presses.

use qlite::helper::Modifiers;
use qlite::hotkey::{vk, Hotkey};

const NONE: Modifiers = Modifiers { ctrl: false, shift: false, alt: false, win: false };

#[test]
fn names_read_in_any_case_and_write_back_the_same() {
    for (text, name) in [
        ("space", "space"),
        ("Ctrl+Space", "ctrl+space"),
        ("alt + q", "alt+q"),
        ("F3", "f3"),
        ("shift+ctrl+P", "ctrl+shift+p"),
        ("win+1", "win+1"),
        ("ctrl+f24", "ctrl+f24"),
        ("alt+enter", "alt+enter"),
    ] {
        let k = Hotkey::parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(k.name(), name);
        assert_eq!(Hotkey::parse(&k.name()), Ok(k));
    }
}

#[test]
fn only_the_exact_modifiers_match() {
    let ctrl = Modifiers { ctrl: true, ..NONE };
    let k = Hotkey::parse("ctrl+space").unwrap();
    assert!(k.matches(vk::SPACE, ctrl));
    assert!(!k.matches(vk::SPACE, NONE), "plain Space is no longer the key");
    assert!(!k.matches(vk::SPACE, Modifiers { shift: true, ..ctrl }));
    assert!(!k.matches(vk::ENTER, ctrl));
    assert!(Hotkey::default().matches(vk::SPACE, NONE));
    assert!(!Hotkey::default().matches(vk::SPACE, ctrl));
}

#[test]
fn keys_the_preview_or_explorer_need_are_refused() {
    for bad in [
        "",
        "ctrl",
        "esc",
        "escape",
        "left",
        "pageup",
        "delete",
        "backspace",
        "p",
        "f",
        "f5",
        "ctrl+a",
        "ctrl+c",
        "ctrl+insert",
        "f25",
        "f0",
        "q+w",
        "enter",
        "ctrl+enter",
        "shift+enter",
    ] {
        assert!(Hotkey::parse(bad).is_err(), "{bad:?}");
    }
    // The same letters with other modifiers are fine.
    for good in ["alt+p", "shift+p", "ctrl+f", "shift+f5", "ctrl+shift+c", "tab"] {
        assert!(Hotkey::parse(good).is_ok(), "{good:?}");
    }
}

// The settings window's key box: a key press becomes the preview key, or says why not.

#[test]
fn a_pressed_key_becomes_the_same_key_the_file_would_name() {
    let ctrl = Modifiers { ctrl: true, ..NONE };
    for (code, mods, name) in [(vk::SPACE, ctrl, "ctrl+space"), (vk::F1 + 2, NONE, "f3"), (0x51, Modifiers { alt: true, ..NONE }, "alt+q"), (0x37, ctrl, "ctrl+7")] {
        let key = Hotkey::from_press(code, mods).unwrap();
        assert_eq!(key.name(), name);
        assert_eq!(Hotkey::parse(name).unwrap(), key);
    }
}

#[test]
fn keys_the_file_cant_name_or_the_preview_uses_are_refused() {
    let ctrl = Modifiers { ctrl: true, ..NONE };
    // Esc, Left, Delete, numpad 1, and the Preview's own keys.
    for (code, mods) in [
        (0x1B, NONE),
        (0x25, NONE),
        (0x2E, NONE),
        (0x61, NONE),
        (vk::F, NONE),
        (vk::P, NONE),
        (vk::F5, NONE),
        (vk::C, ctrl),
        (vk::A, ctrl),
        (vk::ENTER, NONE),
        (vk::ENTER, ctrl),
    ] {
        assert!(Hotkey::from_press(code, mods).is_err(), "{code:#x} {mods:?}");
    }
}

#[test]
fn labels_read_like_the_keys_on_the_keyboard() {
    assert_eq!(Hotkey::parse("ctrl+shift+space").unwrap().label(), "Ctrl + Shift + Space");
    assert_eq!(Hotkey::parse("f3").unwrap().label(), "F3");
    assert_eq!(Hotkey::default().label(), "Space");
}

#[test]
fn a_key_packs_into_one_word_and_back() {
    for name in ["space", "ctrl+space", "ctrl+shift+alt+win+f24", "alt+q", "win+0", "shift+insert"] {
        let key = Hotkey::parse(name).unwrap();
        assert_eq!(Hotkey::unpack(key.pack()), key, "{name}");
    }
    assert_eq!(Hotkey::default().pack(), qlite::hotkey::vk::SPACE as u32);
}

// The Preview's key map: what a key press does in the Preview, shared with the check above.

use qlite::documents::media::PlayKey;
use qlite::documents::Nav;
use qlite::hotkey::Action;

const ALL_MODS: [Modifiers; 16] = {
    let mut all = [NONE; 16];
    let mut i = 0;
    while i < 16 {
        all[i] = Modifiers { ctrl: i & 1 != 0, shift: i & 2 != 0, alt: i & 4 != 0, win: i & 8 != 0 };
        i += 1;
    }
    all
};

fn press(code: u16, mods: Modifiers) -> Option<Action> {
    Hotkey::default().action(code, mods)
}

#[test]
fn the_preview_keys_do_what_they_did() {
    let ctrl = Modifiers { ctrl: true, ..NONE };
    let shift = Modifiers { shift: true, ..NONE };
    assert_eq!(press(vk::SPACE, NONE), Some(Action::PreviewKey));
    assert_eq!(press(vk::SPACE, shift), Some(Action::PreviewKey), "Space with Shift or Ctrl still closes");
    assert_eq!(press(vk::ESCAPE, NONE), Some(Action::Close));
    assert_eq!(press(vk::P, NONE), Some(Action::Pin));
    assert_eq!(press(vk::F, NONE), Some(Action::ToggleView));
    assert_eq!(press(vk::W, NONE), Some(Action::ToggleWrap));
    assert_eq!(press(vk::F5, NONE), Some(Action::Reload));
    assert_eq!(press(vk::A, ctrl), Some(Action::SelectAll));
    assert_eq!(press(vk::C, ctrl), Some(Action::Copy));
    assert_eq!(press(vk::INSERT, ctrl), Some(Action::Copy));
    assert_eq!(press(vk::ENTER, NONE), Some(Action::Play(PlayKey::Toggle)));
    assert_eq!(press(vk::ENTER, ctrl), Some(Action::Play(PlayKey::Toggle)));
    assert_eq!(press(vk::LEFT, NONE), Some(Action::Move { play: Some(PlayKey::Back), nav: Nav::LineLeft }));
    assert_eq!(press(vk::RIGHT, NONE), Some(Action::Move { play: Some(PlayKey::Forward), nav: Nav::LineRight }));
    assert_eq!(press(vk::UP, NONE), Some(Action::Move { play: None, nav: Nav::LineUp }));
    assert_eq!(press(vk::END, ctrl), Some(Action::Move { play: None, nav: Nav::End }));
    assert_eq!(press(vk::NEXT, NONE), Some(Action::Move { play: None, nav: Nav::PageDown }));
}

#[test]
fn letter_keys_fire_only_with_their_own_modifiers() {
    let shift = Modifiers { shift: true, ..NONE };
    let ctrl_shift = Modifiers { ctrl: true, shift: true, ..NONE };
    assert_eq!(press(vk::P, shift), None);
    assert_eq!(press(vk::F, Modifiers { ctrl: true, ..NONE }), None);
    assert_eq!(press(vk::F5, shift), None);
    assert_eq!(press(vk::C, ctrl_shift), None);
    assert_eq!(press(vk::A, NONE), None);
}

#[test]
fn alt_presses_do_nothing_but_the_preview_key() {
    // Windows sends them as system keys (Alt+Space opens the window menu).
    let alt = Modifiers { alt: true, ..NONE };
    for code in [vk::SPACE, vk::ENTER, vk::P, vk::ESCAPE, vk::LEFT] {
        assert_eq!(press(code, alt), None, "{code:#x}");
    }
    let alt_q = Hotkey::parse("alt+q").unwrap();
    assert_eq!(alt_q.action(0x51, alt), Some(Action::PreviewKey));
}

#[test]
fn the_preview_key_comes_first() {
    let shift = Modifiers { shift: true, ..NONE };
    let shift_p = Hotkey::parse("shift+p").unwrap();
    assert_eq!(shift_p.action(vk::P, shift), Some(Action::PreviewKey));
    assert_eq!(shift_p.action(vk::P, NONE), Some(Action::Pin), "plain P still pins");
    let ctrl_space = Hotkey::parse("ctrl+space").unwrap();
    assert_eq!(ctrl_space.action(vk::SPACE, Modifiers { ctrl: true, ..NONE }), Some(Action::PreviewKey));
}

/// The check and the map can't drift: a key is refused exactly when the Preview already
/// gives it some other job.
#[test]
fn a_key_is_refused_exactly_when_the_preview_uses_it() {
    let mut codes: Vec<u16> = vec![vk::SPACE, vk::ENTER, vk::TAB, vk::INSERT];
    codes.extend(vk::F1..vk::F1 + 24);
    codes.extend(b'A' as u16..=b'Z' as u16);
    codes.extend(b'0' as u16..=b'9' as u16);
    for code in codes {
        for mods in ALL_MODS {
            let other_job = !matches!(press(code, mods), None | Some(Action::PreviewKey));
            let refused = Hotkey::from_press(code, mods).is_err();
            assert_eq!(refused, other_job, "{code:#x} {mods:?}");
            let name = Hotkey { vk: code, mods }.name();
            assert_eq!(Hotkey::parse(&name).is_err(), other_job, "{name}");
        }
    }
}

#[test]
fn a_refused_key_says_what_it_does() {
    let why = Hotkey::parse("enter").unwrap_err();
    assert!(why.contains("plays and pauses"), "{why}");
    let why = Hotkey::parse("f5").unwrap_err();
    assert!(why.contains("reloads"), "{why}");
}
