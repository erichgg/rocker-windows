//! What he chose, in a small file a person can read: one name and one value on each line.

use std::io;
use std::path::Path;

use super::shortcut::{Shortcut, USUAL, key_called, key_name, may_talk};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub shortcut_on: bool,
    pub shortcut: Shortcut,
    pub sign: bool,
    pub sound: bool,
    pub talk: bool,
    pub talk_key: u16,
}

/// The mouse's back button.
const BACK: u16 = 0x05;

impl Default for Settings {
    fn default() -> Self {
        Settings { shortcut_on: true, shortcut: USUAL, sign: true, sound: true, talk: false, talk_key: BACK }
    }
}

impl Settings {
    /// What can't be read, or isn't allowed, is as it was at first. Err only when there's a file and it can't be opened.
    pub fn read(file: &Path) -> io::Result<Settings> {
        match std::fs::read_to_string(file) {
            Ok(text) => Ok(Settings::from(&text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(e),
        }
    }

    fn from(text: &str) -> Settings {
        let mut s = Settings::default();
        for (name, value) in text.trim_start_matches('\u{feff}').lines().filter_map(|l| l.split_once(':')) {
            let value = value.trim();
            let on = |was: bool| if value.eq_ignore_ascii_case("on") { true } else if value.eq_ignore_ascii_case("off") { false } else { was };
            match name.trim() {
                "shortcut" => s.shortcut = Shortcut::read(value).filter(|k| k.may_be_ours().is_ok()).unwrap_or(s.shortcut),
                "shortcut on" => s.shortcut_on = on(s.shortcut_on),
                "sign" => s.sign = on(s.sign),
                "sound" => s.sound = on(s.sound),
                "push to talk" => s.talk = on(s.talk),
                "talk key" => s.talk_key = key_called(value).filter(|k| may_talk(*k).is_ok()).unwrap_or(s.talk_key),
                _ => {}
            }
        }
        s
    }

    fn text(&self) -> String {
        let on = |v: bool| if v { "on" } else { "off" };
        let key = key_name(self.talk_key).unwrap_or_default();
        format!("shortcut on: {}\nshortcut: {}\nsign: {}\nsound: {}\npush to talk: {}\ntalk key: {key}\n", on(self.shortcut_on), self.shortcut, on(self.sign), on(self.sound), on(self.talk))
    }

    /// In one step, so a power cut leaves the old one or the new one.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        let new = file.with_extension("new");
        std::fs::write(&new, self.text())?;
        std::fs::rename(&new, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_as_he_left_them() {
        let folder = std::env::temp_dir().join(format!("desk-mic-settings-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("mic-extras.txt");
        assert_eq!(Settings::read(&file).unwrap(), Settings::default());
        let his = Settings { shortcut_on: false, shortcut: Shortcut::read("Ctrl+Shift+F9").unwrap(), sign: false, sound: false, talk: true, talk_key: key_called("Right Ctrl").unwrap() };
        his.save(&file).unwrap();
        assert_eq!(Settings::read(&file).unwrap(), his);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_broken_file_never_turns_push_to_talk_on_or_takes_a_key_he_types() {
        for text in ["", "garbage", "shortcut: M\ntalk key: Space\npush to talk: maybe\nsound:", "shortcut: Ctrl+Alt+V"] {
            assert_eq!(Settings::from(text), Settings::default(), "{text}");
        }
        assert!(!Settings::from("\u{feff}sound: off\r\nshortcut on: on\r\n").sound);
    }
}
