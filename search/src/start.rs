//! The Start surface uses the search index for its apps and recent items.

use std::io::{self, Write};
use std::path::Path;

use crate::act::Deed;
use crate::find::{self, Does, Found, Icon, Items, Kind, Results};

pub const MAX_PINS: usize = 8;
const BIN_ID: &str = "app:recycle-bin";
const BIN: &str = "shell:RecycleBinFolder";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Lock,
    Sleep,
    Restart,
    ShutDown,
}

impl Power {
    pub const ALL: [Self; 4] = [Self::Lock, Self::Sleep, Self::Restart, Self::ShutDown];

    // Only literal prefixes. A typo in an app name mustn't put the PC to sleep.
    pub(crate) fn matching(typed: &str) -> Option<(Self, bool)> {
        let typed = typed.trim();
        if typed.len() < 3 { return None; }
        if typed.eq_ignore_ascii_case("power off") { return Some((Self::ShutDown, true)); }
        let names = [
            ("lock", Self::Lock), ("sleep", Self::Sleep),
            ("restart", Self::Restart), ("reboot", Self::Restart),
            ("shut down", Self::ShutDown), ("shutdown", Self::ShutDown),
        ];
        names.into_iter().find_map(|(name, action)| {
            name.get(..typed.len())?.eq_ignore_ascii_case(typed).then_some((action, name.len() == typed.len()))
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Lock => "Lock",
            Self::Sleep => "Sleep",
            Self::Restart => "Restart",
            Self::ShutDown => "Shut down",
        }
    }
}

pub fn all(items: &Items) -> Results {
    let mut rows: Vec<_> = items.apps.iter().map(|app| find::app(app, items)).collect();
    if let Some(i) = rows.iter().position(|app| app.name.eq_ignore_ascii_case("Recycle Bin")) {
        rows.remove(i);
    }
    rows.push(recycle_bin());
    rows.sort_by_cached_key(|app| app.name.to_lowercase());
    Results { count: rows.len(), rows }
}

pub(crate) fn recycle_bin() -> Found {
    Found {
        kind: Kind::App, name: "Recycle Bin".into(), near: "App".into(), verb: "Open".into(),
        icon: Icon::Basic(rocker_theme::Basic::RecycleBin), does: Does::Deed(Deed::Link(BIN.into())),
        key: BIN_ID.into(), place: String::new(), when: 0, memory: false,
    }
}

pub struct Pins {
    saved: Option<Vec<String>>,
    unreadable: bool,
}

impl Pins {
    pub fn read(folder: &Path) -> Self {
        match std::fs::read(folder.join("start-pins.json")) {
            Ok(bytes) => match serde_json::from_slice::<Vec<String>>(&bytes) {
                Ok(mut saved) => {
                    let mut seen = std::collections::HashSet::new();
                    saved.retain(|key| seen.insert(key.clone()));
                    saved.truncate(MAX_PINS);
                    Self { saved: Some(saved), unreadable: false }
                }
                Err(_) => Self { saved: None, unreadable: true },
            },
            Err(e) => Self { saved: None, unreadable: e.kind() != io::ErrorKind::NotFound },
        }
    }

    pub fn keys(&self, apps: &[Found]) -> Vec<String> {
        if let Some(saved) = &self.saved {
            return saved.clone();
        }
        let mut keys = Vec::new();
        for name in env!("ROCKER_START_PINS").split(';').filter(|name| !name.is_empty()) {
            if let Some(app) = apps.iter().find(|app| app.name.eq_ignore_ascii_case(name)) {
                keys.push(app.key.clone());
            }
        }
        keys.push(BIN_ID.into());
        for app in apps.iter().filter(|app| !app.name.starts_with("Uninstall")) {
            if keys.len() == MAX_PINS {
                break;
            }
            if !keys.contains(&app.key) {
                keys.insert(keys.len() - 1, app.key.clone());
            }
        }
        keys
    }

    pub fn flip(&mut self, folder: &Path, apps: &[Found], key: &str) -> Result<(), String> {
        // The shortcut picker and the main page can both have a selection.
        // Keep the requested state and merge it with the other view's changes.
        static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
        let current = Self::read(folder);
        if self.unreadable || current.unreadable {
            return Err("Couldn’t read Start’s saved pins.".into());
        }
        let had = self.keys(apps).iter().any(|k| k == key);
        let mut pins = current.keys(apps);
        if pins.iter().any(|k| k == key) != had {
            *self = current;
            return Ok(());
        }
        if let Some(i) = pins.iter().position(|pin| pin == key) {
            pins.remove(i);
        } else if pins.len() == MAX_PINS {
            return Err("Unpin an app before adding another.".into());
        } else {
            pins.push(key.into());
        }
        self.write(folder, &pins).map_err(|e| format!("Couldn’t save Start’s pins: {e}"))?;
        self.saved = Some(pins);
        Ok(())
    }

    fn write(&self, folder: &Path, pins: &[String]) -> io::Result<()> {
        std::fs::create_dir_all(folder)?;
        let next = folder.join(format!("start-pins.{}.tmp", std::process::id()));
        let mut file = std::fs::OpenOptions::new().create_new(true).write(true).open(&next)?;
        let result = file.write_all(&serde_json::to_vec(pins)?).and_then(|()| file.sync_all());
        drop(file);
        let result = result.and_then(|()| std::fs::rename(&next, folder.join("start-pins.json")));
        if result.is_err() {
            let _ = std::fs::remove_file(next);
        }
        result
    }
}
