//! Whether "mute all" is on, and whether it should last through a restart of the PC. One small text file.

use std::fs;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::System::SystemInformation::GetTickCount64;

const FILE: &str = "mic-muted.txt";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Saved {
    pub muted: bool,
    pub keep: bool,
    /// When Windows started, in seconds since 1970, at the time this was written.
    pub started: u64,
}

impl Default for Saved {
    fn default() -> Saved {
        // Decision: kept unless he says otherwise. Windows keeps each microphone's mute by itself, so without this the
        // microphones would still be muted, and only the watching for new ones would be gone.
        Saved { muted: false, keep: true, started: started() }
    }
}

pub fn started() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    now.saturating_sub(unsafe { GetTickCount64() } / 1000)
}

impl Saved {
    pub fn read(folder: &Path) -> Saved {
        let mut saved = Saved::default();
        let text = fs::read_to_string(folder.join(FILE)).unwrap_or_default();
        for line in text.trim_start_matches('\u{feff}').lines() {
            match line.split_once(' ') {
                Some(("muted", v)) => saved.muted = v == "yes",
                Some(("keep", v)) => saved.keep = v == "yes",
                Some(("started", v)) => saved.started = v.parse().unwrap_or(saved.started),
                _ => {}
            }
        }
        saved
    }

    pub fn write(&self, folder: &Path) -> io::Result<()> {
        let yes = |v: bool| if v { "yes" } else { "no" };
        let new = folder.join("mic-muted.new");
        fs::write(&new, format!("muted {}\nkeep {}\nstarted {}\n", yes(self.muted), yes(self.keep), started()))?;
        fs::rename(new, folder.join(FILE))
    }

    /// Whether to start muted. A new Desk Control, on the same run of Windows, never unmutes him.
    pub fn muted_now(&self, started: u64) -> bool {
        // The clock can be set right by a minute or so in between.
        self.muted && (self.keep || self.started.abs_diff(started) < 120)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_lasts_through_a_restart_only_if_he_wants_it() {
        let folder = std::env::temp_dir().join(format!("desk-mic-saved-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        assert!(!Saved::read(&folder).muted && Saved::read(&folder).keep, "nothing written yet");
        Saved { muted: true, keep: false, started: 0 }.write(&folder).unwrap();
        let back = Saved::read(&folder);
        assert!(back.muted_now(started()), "Desk Control was updated, and Windows kept running");
        assert!(!back.muted_now(started() + 3600), "Windows restarted");
        assert!(Saved { keep: true, ..back }.muted_now(started() + 3600));
        fs::write(folder.join(FILE), "\u{feff}muted yes\r\nkeep no\r\n").unwrap();
        assert!(Saved::read(&folder).muted && !Saved::read(&folder).keep);
        fs::remove_dir_all(folder).unwrap();
    }
}
