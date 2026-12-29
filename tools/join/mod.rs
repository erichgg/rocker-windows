//! Everything Desk Control calls to have the three tools: `Pages` for the Disk and Apps tabs, and `panel` for the one over
//! the tray icon. Desk Control and the test program both include this file, so what's tested is what runs.

pub mod apps;
pub mod disk;
pub mod steady;
pub mod volume;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use desk_tools::Log;
use desk_tools::apps::{Ask, Where};
use desk_tools::disk::{Drive, Kept};
use desk_tools::disk::keep::{self, Scanner};
use desk_tools::sound::Sound;
use slint::ComponentHandle;

use crate::{DeskWindow, Volume};

/// Which tab each is, in the title bar.
pub const DISK: i32 = 2;
pub const APPS: i32 = 3;

/// Opens a folder in Explorer, or says why not.
type Show = Rc<dyn Fn(&str) -> Result<(), String>>;

/// The two tabs. Nothing is read until one of them is opened, and dropping this ends everything.
pub struct Pages {
    ui: slint::Weak<DeskWindow>,
    log: Log,
    scans: Kept,
    at: Option<Where>,
    fixture: Option<PathBuf>,
    show: Show,
    disks: RefCell<Option<Rc<disk::Disks>>>,
    apps: RefCell<Option<(desk_tools::apps::Apps, Box<dyn Fn(Ask)>)>>,
    fixture_apps: Option<Rc<apps::AppList>>,
    tab: Cell<i32>,
    there: Cell<bool>,
}

impl Pages {
    /// `scans` is where the scans are kept (`disk::keep`), and a folder with older ones, if there is one. `at` is `Where::here` with the note the tray program keeps.
    pub fn new(ui: &DeskWindow, log: Log, scans: Kept, at: Where, show: impl Fn(&str) -> Result<(), String> + 'static) -> Pages {
        Self::with(ui, log, scans, Some(at), None, Rc::new(show))
    }

    /// No installed catalogue, Windows startup entries, or real drive is queried in a fixture.
    #[allow(dead_code)]
    pub fn fixture(ui: &DeskWindow, log: Log, home: PathBuf) -> Pages {
        let show: Show = Rc::new(|_| Err("File Explorer is outside this fixture.".into()));
        // Without a stand-in for the drive there's nothing to ask, and certainly not the real one.
        let stand_in = home.join("drive");
        let drive = if stand_in.is_dir() { Drive::StandIn(stand_in) } else { Drive::None };
        let scans = Kept { own: keep::folder(&home), history: home.join("disk-scans"), drive };
        let mut pages = Self::with(ui, log.clone(), scans, None, Some(home), show);
        pages.fixture_apps = Some(apps::connect_fixture(ui, log));
        pages
    }

    fn with(ui: &DeskWindow, log: Log, scans: Kept, at: Option<Where>, fixture: Option<PathBuf>, show: Show) -> Pages {
        Pages { ui: ui.as_weak(), log, scans, at, fixture, show, disks: Default::default(), apps: Default::default(), fixture_apps: None, tab: Cell::new(0), there: Cell::new(true) }
    }

    #[allow(dead_code)]
    pub fn finish(&self) {
        if let Some(d) = self.disks.borrow().as_ref() { d.finish(); }
    }

    /// Say which tab he's on, and whether the window is the one in front. Call it when he picks a tab, and as often as you
    /// like besides: when nothing changed, it does nothing.
    pub fn seen(&self, tab: i32, there: bool) {
        let (was, was_there) = (self.tab.replace(tab), self.there.replace(there));
        let Some(ui) = self.ui.upgrade() else { return };
        if was == DISK && tab != DISK {
            self.disks.borrow().iter().for_each(|d| d.leave());
        }
        if tab == DISK && was != DISK {
            let show = self.show.clone();
            let mut disks = self.disks.borrow_mut();
            let disks = disks.get_or_insert_with(|| disk::connect(&ui, self.log.clone(), move |f| show(f)));
            if let Some(home) = &self.fixture {
                // Sample scans are only shown. A fixture with a stand-in for the drive, or with scans of its own, goes the
                // way it does for him, and what's scanned is the stand-in.
                let drive = self.scans.drive != Drive::None;
                if drive || self.scans.own.is_dir() {
                    let scanner = Scanner::here().filter(|_| drive).map(|s| Scanner { fake: Some(home.clone()), ..s });
                    disks.open_with(&self.scans, scanner);
                } else {
                    if home.join("delay-drives").exists() {
                        disks.delayed_fixture(self.scans.history.clone(), home.join("fail-drives").exists());
                    } else {
                        disks.open_fixture(&self.scans.history);
                    }
                }
            } else {
                disks.open(&self.scans);
            }
        }
        if tab == APPS && was != APPS {
            apps::revisit(&ui);
            if let Some(apps) = &self.fixture_apps {
                if self.fixture.as_ref().is_some_and(|home| home.join("delay-inventory").exists()) {
                    apps.delayed_fixture(self.fixture.as_ref().is_some_and(|home| home.join("fail-inventory").exists()));
                } else {
                    apps.show_fixture();
                }
            }
        }
        if tab == APPS && let Some(at) = &self.at {
            let mut apps = self.apps.borrow_mut();
            match &*apps {
                // It's still there from last time, so it only looks for what changed. The Store never says when an app goes.
                Some((_, ask)) if was != APPS || there && !was_there => ask(Ask::Again),
                Some(_) => {}
                None => {
                    let show = self.show.clone();
                    let engine = apps::start(&ui, at.clone(), self.log.clone(), move |f| show(f));
                    let ask = Box::new(engine.asker());
                    *apps = Some((engine, ask));
                }
            }
        }
    }
}

/// The panel over the tray icon. It shows itself, once it knows how tall it is: `place` has to give the window the size
/// `Volume.panel-wide` by `Volume.panel-tall` and put it by the icon. That's called again when the size changes. `measure`
/// has to set `Volume.room`, the most height the volume may have, and it's called each time what's playing has changed. The
/// panel is there for as long as the answer is kept.
pub fn panel(ui: &DeskWindow, log: Log, read_usage: bool, measure: impl Fn(&DeskWindow) + 'static, place: impl Fn(&DeskWindow) + 'static) -> Sound {
    let volume = ui.global::<Volume>();
    measure(ui);
    let gb = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
    if read_usage {
        if let Some((all, used)) = desk_tools::program::memory() {
            volume.set_memory(format!("{:.1} of {:.1} GB", gb(used), gb(all)).into());
        }
        if let Some((_, free)) = desk_tools::disk::space() {
            volume.set_free(format!("{} free", desk_tools::disk::as_windows_says(free)).into());
        }
    } else {
        volume.set_memory("19.4 of 32.0 GB".into());
        volume.set_free("412 GB free".into());
    }
    let (sound, volumes) = volume::start(ui, log.clone());
    let (window, size) = (ui.as_weak(), Cell::new(None));
    let fit = Rc::new(move || {
        let Some(ui) = window.upgrade() else { return };
        measure(&ui);
        let now = (ui.get_panel_wide(), ui.get_panel_tall());
        let before = size.replace(Some(now));
        if before != Some(now) {
            place(&ui);
        }
        if before.is_none()
            && let Err(e) = ui.show()
        {
            log(&format!("FAILED panel: {e}"));
            let _ = slint::quit_event_loop();
        }
    });
    volumes.after_drawing(fit.clone());
    // Windows' sound service can be slow, or stopped. The rest of the panel is there without it.
    slint::Timer::single_shot(Duration::from_millis(150), move || {
        if !volumes.has_drawn() {
            fit();
        }
    });
    sound
}
