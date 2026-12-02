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
        ("enter", "enter"),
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
    for bad in ["", "ctrl", "esc", "escape", "left", "pageup", "delete", "backspace", "p", "f", "f5", "ctrl+a", "ctrl+c", "ctrl+insert", "f25", "f0", "q+w"] {
        assert!(Hotkey::parse(bad).is_err(), "{bad:?}");
    }
    // The same letters with other modifiers are fine.
    for good in ["alt+p", "ctrl+f", "shift+f5", "ctrl+shift+c"] {
        assert!(Hotkey::parse(good).is_ok(), "{good:?}");
    }
}
