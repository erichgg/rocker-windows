//! Joins them to the icon and the panel, which only know the trait in ../screens/mod.rs.

use std::path::{Path, PathBuf};

use super::Extras;
use crate::screens::{self, Handle, Switch};
use crate::{Log, Now};

/// What the app hands to `Screens::start`. Nothing runs until the icon does.
pub struct Joined {
    log: Log,
    home: PathBuf,
    /// None when they couldn't start. The icon and the panel work without them.
    pub(super) extras: Option<Extras>,
}

impl Joined {
    pub fn new(log: Log, home: &Path) -> Joined {
        Joined { log, home: home.to_path_buf(), extras: None }
    }
}

impl screens::Extras for Joined {
    fn start(&mut self, mic: Handle) {
        match Extras::start_in(self.log.clone(), &self.home, mic.is_fixture() || crate::fixture_mode(), move |on| mic.mute_all(on)) {
            Ok(extras) => self.extras = Some(extras),
            Err(e) => (self.log)(&format!("FAILED mic: the shortcut, the sign, and the sounds: {e}")),
        }
    }

    fn keys(&self) -> String {
        self.extras.as_ref().map(Extras::keys).unwrap_or_default()
    }

    fn changed(&mut self, _: &Now, now: &Now) {
        self.extras.iter().for_each(|e| e.changed(now));
    }

    fn switches(&self) -> Vec<Switch> {
        let all = self.extras.iter().flat_map(Extras::switches);
        all.map(|s| Switch { id: s.id.into(), text: s.text, on: s.on }).collect()
    }

    fn flip(&mut self, id: &str) {
        self.extras.iter().for_each(|e| e.flip(id));
    }
}
