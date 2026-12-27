//! The preview key: the key that opens and closes a Preview. Space unless the settings file
//! names another (`[keys] preview = "ctrl+space"`).
//!
//! Written as modifiers and one key joined by `+`, in any case: `space`, `ctrl+space`,
//! `alt+q`, `f3`, `ctrl+shift+p`. Keys that already mean something to the Helper (Esc, the
//! arrows, paging, Delete) have no name here, and a key the Preview's [key map](Hotkey::action)
//! gives another job can't be chosen.

use crate::documents::media::PlayKey;
use crate::documents::Nav;
use crate::helper::Modifiers;
use crate::lang::{fill, t};
use crate::phrase;

/// Virtual-key codes (the Win32 `VK_*` values), kept here so this module needs no Windows API.
pub mod vk {
    pub const SPACE: u16 = 0x20;
    pub const ENTER: u16 = 0x0D;
    pub const TAB: u16 = 0x09;
    pub const ESCAPE: u16 = 0x1B;
    pub const PRIOR: u16 = 0x21;
    pub const NEXT: u16 = 0x22;
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const INSERT: u16 = 0x2D;
    pub const F1: u16 = 0x70;
    pub const A: u16 = 0x41;
    pub const C: u16 = 0x43;
    pub const F: u16 = 0x46;
    pub const P: u16 = 0x50;
    pub const T: u16 = 0x54;
    pub const W: u16 = 0x57;
    pub const F5: u16 = 0x74;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    /// The key's virtual-key code.
    pub vk: u16,
    /// Exactly these modifiers must be held, no more and no fewer.
    pub mods: Modifiers,
}

impl Default for Hotkey {
    fn default() -> Self {
        Hotkey { vk: vk::SPACE, mods: Modifiers::default() }
    }
}

impl Hotkey {
    /// Reads `"ctrl+space"` and the like. `Err` says why it can't be used.
    pub fn parse(text: &str) -> Result<Hotkey, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("no key given".into());
        }
        let mut mods = Modifiers::default();
        let mut key = None;
        for part in text.split('+').map(|p| p.trim().to_ascii_lowercase()) {
            let flag = match part.as_str() {
                "ctrl" | "control" => &mut mods.ctrl,
                "shift" => &mut mods.shift,
                "alt" => &mut mods.alt,
                "win" | "windows" => &mut mods.win,
                name => {
                    if key.is_some() {
                        return Err("more than one key; join modifiers and one key with +".into());
                    }
                    key = Some(key_code(name).ok_or_else(|| format!("{name:?} is not a key qlite knows"))?);
                    continue;
                }
            };
            if *flag {
                return Err(format!("{part} is named twice"));
            }
            *flag = true;
        }
        let Some(vk) = key else { return Err("only modifiers; add a key such as space".into()) };
        Hotkey { vk, mods }.free()
    }

    /// The key pressed in the settings window's key box: virtual-key code `vk` with `mods`
    /// held. `Err` says why it can't be the preview key (a key the file can't name, or one
    /// the Preview already uses).
    pub fn from_press(vk: u16, mods: Modifiers) -> Result<Hotkey, String> {
        let known = key_code(&key_name(vk)) == Some(vk);
        if !known {
            return Err(t("qlite can't use that key; try Space, a letter, a digit or F1 to F24").into());
        }
        Hotkey { vk, mods }.free()
    }

    /// For people: `Ctrl + Space`, `F3`.
    pub fn label(&self) -> String {
        self.name()
            .split('+')
            .map(|p| match p {
                "ctrl" => "Ctrl".to_string(),
                "shift" => "Shift".to_string(),
                "alt" => "Alt".to_string(),
                "win" => "Win".to_string(),
                p => {
                    let mut c = p.chars();
                    c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
                }
            })
            .collect::<Vec<_>>()
            .join(" + ")
    }

    /// Whether this key press is the preview key: the same key with exactly its modifiers.
    pub fn matches(&self, vk: u16, held: Modifiers) -> bool {
        self.vk == vk && self.mods == held
    }

    /// Plain Space, as Explorer users expect. The Helper lets it through to the app; any
    /// other preview key is kept from the app when it opens or closes a Preview, so (say)
    /// Ctrl+Space doesn't also change Explorer's selection.
    pub fn is_plain_space(&self) -> bool {
        *self == Hotkey::default()
    }

    /// What pressing `vk` with exactly `held` does in a Preview whose preview key is `self`.
    /// The preview key comes first; anything else is looked up in [`KEYS`].
    pub fn action(&self, vk: u16, held: Modifiers) -> Option<Action> {
        if self.matches(vk, held) {
            return Some(Action::PreviewKey);
        }
        map_entry(vk, held).map(|e| e.action)
    }

    /// `Ok(self)` unless the key map already gives this key a job other than the preview key's.
    fn free(self) -> Result<Hotkey, String> {
        match map_entry(self.vk, self.mods) {
            Some(e) if e.action != Action::PreviewKey => Err(fill(t(e.taken), &[("key", &self.label())])),
            _ => Ok(self),
        }
    }

    /// The key in one word, so a keyboard hook or a window reads it with a single atomic
    /// load: the virtual-key code, then one bit per modifier.
    pub fn pack(&self) -> u32 {
        let m = self.mods;
        self.vk as u32 | (m.ctrl as u32) << 16 | (m.shift as u32) << 17 | (m.alt as u32) << 18 | (m.win as u32) << 19
    }

    /// The key [`Hotkey::pack`] made this word from.
    pub fn unpack(v: u32) -> Hotkey {
        let bit = |n: u32| v & (1 << n) != 0;
        Hotkey { vk: v as u16, mods: Modifiers { ctrl: bit(16), shift: bit(17), alt: bit(18), win: bit(19) } }
    }

    /// As the settings file would write it, e.g. `ctrl+space`.
    pub fn name(&self) -> String {
        let mut parts: Vec<String> = [(self.mods.ctrl, "ctrl"), (self.mods.shift, "shift"), (self.mods.alt, "alt"), (self.mods.win, "win")]
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, n)| n.to_string())
            .collect();
        parts.push(key_name(self.vk));
        parts.join("+")
    }
}

/// What a key press does in the Preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Close, as the preview key does (a pinned Preview stays open).
    PreviewKey,
    /// Esc: close the Preview, pinned or not.
    Close,
    SelectAll,
    Copy,
    Pin,
    /// Fill or fit.
    ToggleView,
    /// Page thumbnails shown or hidden.
    ToggleThumbnails,
    /// Long lines wrapped or not.
    ToggleWrap,
    Reload,
    /// Audio and video only; other documents ignore it.
    Play(PlayKey),
    /// Audio and video take `play` when it is set; everything else moves by `nav`.
    Move {
        play: Option<PlayKey>,
        nav: Nav,
    },
}

/// Which modifiers a [`KEYS`] entry fires with.
#[derive(Clone, Copy)]
enum Held {
    /// No modifier at all.
    None,
    /// Ctrl and nothing else.
    Ctrl,
    /// Any mix of Ctrl, Shift and Win. Alt turns a press into a system key, which the
    /// Preview leaves to Windows (Alt+Space opens the window menu).
    AnyButAlt,
}

struct Entry {
    vk: u16,
    held: Held,
    action: Action,
    /// Why the settings window can't take this key as the preview key.
    taken: &'static str,
}

/// The Preview's keys, besides its preview key. The Preview window acts on these and the
/// preview key may not be any of them, so the two can't disagree.
const KEYS: &[Entry] = &[
    Entry { vk: vk::SPACE, held: Held::AnyButAlt, action: Action::PreviewKey, taken: phrase!("{key} already closes it in the Preview") },
    Entry { vk: vk::ESCAPE, held: Held::AnyButAlt, action: Action::Close, taken: phrase!("{key} already closes it in the Preview") },
    Entry { vk: vk::A, held: Held::Ctrl, action: Action::SelectAll, taken: phrase!("{key} already selects everything in the Preview") },
    Entry { vk: vk::C, held: Held::Ctrl, action: Action::Copy, taken: phrase!("{key} already copies in the Preview") },
    Entry { vk: vk::INSERT, held: Held::Ctrl, action: Action::Copy, taken: phrase!("{key} already copies in the Preview") },
    Entry { vk: vk::P, held: Held::None, action: Action::Pin, taken: phrase!("{key} already pins it in the Preview") },
    Entry { vk: vk::F, held: Held::None, action: Action::ToggleView, taken: phrase!("{key} already switches between fill and fit in the Preview") },
    Entry { vk: vk::T, held: Held::None, action: Action::ToggleThumbnails, taken: phrase!("{key} already shows or hides page thumbnails in the Preview") },
    Entry { vk: vk::W, held: Held::None, action: Action::ToggleWrap, taken: phrase!("{key} already switches line wrap in the Preview") },
    Entry { vk: vk::F5, held: Held::None, action: Action::Reload, taken: phrase!("{key} already reloads the file in the Preview") },
    Entry { vk: vk::ENTER, held: Held::AnyButAlt, action: Action::Play(PlayKey::Toggle), taken: phrase!("{key} already plays and pauses audio and video in the Preview") },
    Entry { vk: vk::LEFT, held: Held::AnyButAlt, action: Action::Move { play: Some(PlayKey::Back), nav: Nav::LineLeft }, taken: phrase!("{key} already moves in the Preview") },
    Entry { vk: vk::RIGHT, held: Held::AnyButAlt, action: Action::Move { play: Some(PlayKey::Forward), nav: Nav::LineRight }, taken: phrase!("{key} already moves in the Preview") },
    Entry { vk: vk::UP, held: Held::AnyButAlt, action: Action::Move { play: None, nav: Nav::LineUp }, taken: phrase!("{key} already moves in the Preview") },
    Entry { vk: vk::DOWN, held: Held::AnyButAlt, action: Action::Move { play: None, nav: Nav::LineDown }, taken: phrase!("{key} already moves in the Preview") },
    Entry { vk: vk::PRIOR, held: Held::AnyButAlt, action: Action::Move { play: None, nav: Nav::PageUp }, taken: phrase!("{key} already moves in the Preview") },
    Entry { vk: vk::NEXT, held: Held::AnyButAlt, action: Action::Move { play: None, nav: Nav::PageDown }, taken: phrase!("{key} already moves in the Preview") },
    Entry { vk: vk::HOME, held: Held::AnyButAlt, action: Action::Move { play: None, nav: Nav::Home }, taken: phrase!("{key} already moves in the Preview") },
    Entry { vk: vk::END, held: Held::AnyButAlt, action: Action::Move { play: None, nav: Nav::End }, taken: phrase!("{key} already moves in the Preview") },
];

fn map_entry(vk: u16, held: Modifiers) -> Option<&'static Entry> {
    let ctrl_only = Modifiers { ctrl: true, ..Modifiers::default() };
    KEYS.iter().find(|e| {
        e.vk == vk
            && match e.held {
                Held::None => !held.any(),
                Held::Ctrl => held == ctrl_only,
                Held::AnyButAlt => !held.alt,
            }
    })
}

/// The key names the settings file takes. Esc, the arrows, Home/End/Page keys, Delete and
/// Backspace are left out on purpose.
fn key_code(name: &str) -> Option<u16> {
    match name {
        "space" => Some(vk::SPACE),
        "enter" | "return" => Some(vk::ENTER),
        "tab" => Some(vk::TAB),
        "insert" | "ins" => Some(vk::INSERT),
        _ => {
            if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
                return (1..=24).contains(&n).then(|| vk::F1 + n - 1);
            }
            match name.as_bytes() {
                [c @ b'a'..=b'z'] => Some(c.to_ascii_uppercase() as u16),
                [c @ b'0'..=b'9'] => Some(*c as u16),
                _ => None,
            }
        }
    }
}

fn key_name(code: u16) -> String {
    match code {
        vk::SPACE => "space".into(),
        vk::ENTER => "enter".into(),
        vk::TAB => "tab".into(),
        vk::INSERT => "insert".into(),
        c if (vk::F1..vk::F1 + 24).contains(&c) => format!("f{}", c - vk::F1 + 1),
        c => (c as u8 as char).to_ascii_lowercase().to_string(),
    }
}
