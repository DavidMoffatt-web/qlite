//! The preview key: the key that opens and closes a Preview. Space unless the settings file
//! names another (`[keys] preview = "ctrl+space"`).
//!
//! Written as modifiers and one key joined by `+`, in any case: `space`, `ctrl+space`,
//! `alt+q`, `f3`, `ctrl+shift+p`. Keys that already mean something to the Helper or the
//! Preview (Esc, the arrows, paging, Delete, and the Preview's own P, F, F5, Ctrl+A,
//! Ctrl+C) can't be chosen.

use crate::helper::Modifiers;

/// Virtual-key codes (the Win32 `VK_*` values), kept here so this module needs no Windows API.
pub mod vk {
    pub const SPACE: u16 = 0x20;
    pub const ENTER: u16 = 0x0D;
    pub const TAB: u16 = 0x09;
    pub const INSERT: u16 = 0x2D;
    pub const F1: u16 = 0x70;
    pub const A: u16 = 0x41;
    pub const C: u16 = 0x43;
    pub const F: u16 = 0x46;
    pub const P: u16 = 0x50;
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
        let hotkey = Hotkey { vk, mods };
        if hotkey.taken() {
            return Err("that key already does something in the Preview".into());
        }
        Ok(hotkey)
    }

    /// The key pressed in the settings window's key box: virtual-key code `vk` with `mods`
    /// held. `Err` says why it can't be the preview key (a key the file can't name, or one
    /// the Preview already uses).
    pub fn from_press(vk: u16, mods: Modifiers) -> Result<Hotkey, String> {
        let known = key_code(&key_name(vk)) == Some(vk);
        if !known {
            return Err("qlite can't use that key; try Space, a letter, a digit or F1 to F24".into());
        }
        let hotkey = Hotkey { vk, mods };
        if hotkey.taken() {
            return Err("that key already does something in the Preview".into());
        }
        Ok(hotkey)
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

    /// The Preview's own keys, which the preview key can't take over.
    fn taken(&self) -> bool {
        let none = !self.mods.any();
        let ctrl_only = self.mods == Modifiers { ctrl: true, ..Modifiers::default() };
        (none && [vk::P, vk::F, vk::F5].contains(&self.vk)) || (ctrl_only && [vk::A, vk::C, vk::INSERT].contains(&self.vk))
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
