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
    for (code, mods) in [(0x1B, NONE), (0x25, NONE), (0x2E, NONE), (0x61, NONE), (vk::F, NONE), (vk::P, NONE), (vk::F5, NONE), (vk::C, ctrl), (vk::A, ctrl)] {
        assert!(Hotkey::from_press(code, mods).is_err(), "{code:#x} {mods:?}");
    }
}

#[test]
fn labels_read_like_the_keys_on_the_keyboard() {
    assert_eq!(Hotkey::parse("ctrl+shift+space").unwrap().label(), "Ctrl + Shift + Space");
    assert_eq!(Hotkey::parse("f3").unwrap().label(), "F3");
    assert_eq!(Hotkey::default().label(), "Space");
}
