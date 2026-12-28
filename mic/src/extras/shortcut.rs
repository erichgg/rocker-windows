//! A key, or keys pressed together: how they're written, which ones may be the shortcut, and which may be the talk key.
//!
//! The rules on keys he types with follow MicMute's Config.cs (MIT, see ../../THIRD-PARTY.md).

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcut {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Windows' own number for it.
    pub key: u16,
}

/// Ctrl+Alt+M, as in the approved mockup.
pub const USUAL: Shortcut = Shortcut { ctrl: true, alt: true, shift: false, key: b'M' as u16 };

/// The ones Desk Control uses already, in ../../../app/src/helpers.rs, and the one it can take from Task Manager.
const OURS: [&str; 4] = ["Alt+Space", "Ctrl+Alt+Space", "Ctrl+Alt+V", "Ctrl+Shift+Esc"];

const NAMED: [(&str, u16); 38] = [
    ("Mouse middle", 0x04), ("Mouse back", 0x05), ("Mouse forward", 0x06),
    ("Tab", 0x09), ("Enter", 0x0D), ("Pause", 0x13), ("Caps Lock", 0x14), ("Esc", 0x1B), ("Space", 0x20),
    ("Page Up", 0x21), ("Page Down", 0x22), ("End", 0x23), ("Home", 0x24), ("Left", 0x25), ("Up", 0x26), ("Right", 0x27), ("Down", 0x28),
    ("Insert", 0x2D), ("Delete", 0x2E),
    ("Num *", 0x6A), ("Num +", 0x6B), ("Num -", 0x6D), ("Num .", 0x6E), ("Num /", 0x6F), ("Scroll Lock", 0x91),
    ("Left Shift", 0xA0), ("Right Shift", 0xA1), ("Left Ctrl", 0xA2), ("Right Ctrl", 0xA3), ("Left Alt", 0xA4), ("Right Alt", 0xA5),
    (";", 0xBA), ("=", 0xBB), (",", 0xBC), ("-", 0xBD), (".", 0xBE), ("/", 0xBF), ("`", 0xC0),
];

const fn is_f(key: u16) -> bool {
    key >= 0x70 && key <= 0x87
}

pub fn key_name(key: u16) -> Option<String> {
    match key {
        0x30..=0x39 | 0x41..=0x5A => Some((key as u8 as char).to_string()),
        0x60..=0x69 => Some(format!("Num {}", key - 0x60)),
        k if is_f(k) => Some(format!("F{}", k - 0x6F)),
        k => NAMED.iter().find(|(_, n)| *n == k).map(|(name, _)| name.to_string()),
    }
}

pub fn key_called(name: &str) -> Option<u16> {
    (1..=0xFE).find(|k| key_name(*k).is_some_and(|n| n.eq_ignore_ascii_case(name.trim())))
}

impl fmt::Display for Shortcut {
    /// "Ctrl+Alt+M", as it's saved.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (on, name) in [(self.ctrl, "Ctrl+"), (self.alt, "Alt+"), (self.shift, "Shift+")] {
            f.write_str(if on { name } else { "" })?;
        }
        f.write_str(&key_name(self.key).unwrap_or_else(|| format!("key {}", self.key)))
    }
}

impl Shortcut {
    pub fn read(text: &str) -> Option<Shortcut> {
        let mut s = Shortcut { ctrl: false, alt: false, shift: false, key: 0 };
        let mut rest = text.trim();
        // From the front, because a key can be called "Num +".
        while let Some((first, after)) = rest.split_once('+') {
            match first.trim().to_ascii_lowercase().as_str() {
                "ctrl" => s.ctrl = true,
                "alt" => s.alt = true,
                "shift" => s.shift = true,
                _ => break,
            }
            rest = after;
        }
        s.key = key_called(rest)?;
        Some(s)
    }

    /// "Ctrl Alt M", as the mockup's button has it.
    pub fn on_button(&self) -> String {
        let key = key_name(self.key).unwrap_or_default();
        [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift")].iter().filter(|(on, _)| *on).map(|(_, n)| format!("{n} ")).collect::<String>() + &key
    }

    /// Err says why not, in words for the screen. While a shortcut is ours, no other program gets those keys.
    pub fn may_be_ours(&self) -> Result<(), String> {
        let held = [self.ctrl, self.alt, self.shift].iter().filter(|h| **h).count();
        if key_name(self.key).is_none() || (0x04..=0x06).contains(&self.key) || (0xA0..=0xA5).contains(&self.key) {
            return Err("That can't be a shortcut. Use Ctrl, Alt, and a letter".into());
        }
        if OURS.contains(&self.to_string().as_str()) {
            return Err(format!("Rocker already uses {self}"));
        }
        if self.ctrl && self.alt && self.key == 0x2E {
            return Err("Windows keeps Ctrl+Alt+Delete for itself".into());
        }
        // F13 to F24, Pause, and Scroll Lock do nothing in almost every program, so they're fine alone.
        let spare = self.key >= 0x7C && self.key <= 0x87 || self.key == 0x13 || self.key == 0x91;
        if held < 2 && !spare {
            return Err(format!("{self} would stop working in every other program. Add Ctrl and Alt"));
        }
        Ok(())
    }
}

/// The talk key is only looked at, never taken, so what it types still types. Err says why it's a bad idea.
pub fn may_talk(key: u16) -> Result<(), String> {
    let name = key_name(key).ok_or("That key can't be used")?;
    // Held down without a thought while typing, so each would open the microphone.
    let typing = matches!(key, 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F | 0x09 | 0x0D | 0x1B | 0x20..=0x2E | 0xA0..=0xA2 | 0xA4 | 0xBA..=0xC0);
    if typing { Err(format!("{name} is used while typing, so typing would open your mic")) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str) -> Shortcut {
        Shortcut::read(text).unwrap_or_else(|| panic!("{text}"))
    }

    #[test]
    fn written_and_read_back_the_same() {
        assert_eq!((USUAL.to_string().as_str(), USUAL.on_button().as_str()), ("Ctrl+Alt+M", "Ctrl Alt M"));
        for text in ["Ctrl+Alt+M", "Ctrl+Alt+Shift+Num +", "Ctrl+Shift+F9", "F13", "Scroll Lock", "Ctrl+Alt+Page Up"] {
            assert_eq!(s(text).to_string(), text);
        }
        assert_eq!(s("ctrl + alt + m"), USUAL);
        assert!([ "", "Ctrl+Alt", "Ctrl+Alt+", "Hyper+M", "M+Ctrl"].iter().all(|t| Shortcut::read(t).is_none()));
        // Every key has one name, and it finds the same key.
        for key in 1..=0xFE {
            assert!(key_name(key).is_none_or(|n| key_called(&n) == Some(key)), "{key}");
        }
    }

    #[test]
    fn a_shortcut_never_takes_what_he_types_or_what_desk_control_has() {
        for good in ["Ctrl+Alt+M", "Ctrl+Shift+M", "F13", "Pause", "Ctrl+Alt+F1"] {
            assert_eq!(s(good).may_be_ours(), Ok(()), "{good}");
        }
        for bad in ["M", "Shift+M", "Ctrl+C", "F5", "Space", "Alt+Space", "Ctrl+Alt+V", "Ctrl+Alt+Space", "Ctrl+Shift+Esc", "Ctrl+Alt+Delete", "Right Ctrl", "Mouse back"] {
            assert!(s(bad).may_be_ours().is_err(), "{bad}");
        }
    }

    #[test]
    fn the_talk_key_isnt_one_he_types_with() {
        assert!(["Mouse back", "Mouse forward", "Right Ctrl", "Right Alt", "Caps Lock", "F13", "F8"].iter().all(|k| may_talk(key_called(k).unwrap()).is_ok()));
        assert!(["V", "Space", "Left Shift", "Left Ctrl", "Enter", "5", "Num 5", "."].iter().all(|k| may_talk(key_called(k).unwrap()).is_err()));
    }
}
