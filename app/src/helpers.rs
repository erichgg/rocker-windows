//! The search and clipboard history, which live in the tray's own process so a shortcut opens them at once. Both have
//! their own threads, asleep until they're needed. A search that's switched off isn't started at all.

use std::process::Command;
use std::sync::{Arc, Mutex};

use desk_clipboard::Clipboard;
use desk_control::PRIVATE_BUILD;
use desk_control::engine::{Engine, Outcome};
use desk_control::error::Result;
use desk_control::look::{Colour, Effect, Look, LightId};
use desk_control::pc::apps::Kind;
use desk_control::pc::Snapshot;
use desk_mic::extras::Joined;
use desk_mic::screens::{Screens, left_muted};
use desk_search::peek::Peek;
use desk_search::{Config, Memory, Search, Thing};
use windows_sys::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, GetLastError, HWND};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use crate::tray::KEYS_AGAIN;

#[cfg(not(feature = "released"))]
pub(crate) mod search_fixture;

fn start_search(home: &std::path::Path, host: Arc<dyn desk_search::Host>) -> Search {
    #[cfg(not(feature = "released"))]
    if let Some(folder) = desk_control::fake::folder() {
        return search_fixture::start(folder, host);
    }
    Search::start(Config::standard(home), host)
}

/// The numbers Windows gives back when one of our shortcuts is pressed.
pub const SEARCH: usize = 1;
pub const CLIPS: usize = 2;
/// The search too, for as long as another program has Alt+Space.
const SEARCH_MEANWHILE: usize = 3;

struct Shortcut {
    id: usize,
    with: HOT_KEY_MODIFIERS,
    key: u32,
    name: &'static str,
    /// In a test that asks for real ones, what it takes instead: a key no keyboard here has.
    test: u16,
}

const ALT_SPACE: Shortcut = Shortcut { id: SEARCH, with: MOD_ALT, key: VK_SPACE as u32, name: "Alt+Space", test: VK_F24 };
const CTRL_ALT_SPACE: Shortcut = Shortcut { id: SEARCH_MEANWHILE, with: MOD_CONTROL | MOD_ALT, key: VK_SPACE as u32, name: "Ctrl+Alt+Space", test: VK_F23 };
const CTRL_ALT_V: Shortcut = Shortcut { id: CLIPS, with: MOD_CONTROL | MOD_ALT, key: 'V' as u32, name: "Ctrl+Alt+V", test: VK_F22 };
/// Other programs have both of the search's shortcuts.
const NO_SHORTCUT: &str = "No shortcut";
pub const SEARCH_WORDS: [&str; 5] = ["", "Off", "Alt Space", "Ctrl Alt Space", NO_SHORTCUT];

/// How often one that's taken is asked for again. Only then does anything wake up for it.
const AGAIN: u32 = 3000;

/// What the minute's reading found, for the search to show without reading it all again.
pub type LastMemory = Arc<Mutex<Option<Memory>>>;

struct Things {
    engine: Arc<Engine>,
    memory: LastMemory,
}

fn failed(done: Result<Vec<(LightId, Outcome)>>) -> std::result::Result<(), String> {
    for (id, outcome) in done.map_err(|e| e.to_string())? {
        if let Outcome::Failed(why) = outcome {
            return Err(format!("the {}: {why}", id.name()));
        }
    }
    Ok(())
}

fn first_colour(look: &Look) -> Option<[u8; 3]> {
    LightId::ALL.into_iter().filter_map(|id| look.get(id)).find_map(|l| match &l.effect {
        Effect::Solid(Colour(r, g, b)) => Some([*r, *g, *b]),
        _ => None,
    })
}

impl desk_search::Host for Things {
    fn log(&self, line: &str) {
        self.engine.log().line(line);
    }

    fn things(&self) -> Vec<Thing> {
        let thing = |id: &str, name: &str, near: &str, verb: &str, words: &str, icon: &str| Thing {
            id: id.into(),
            name: name.into(),
            near: near.into(),
            verb: verb.into(),
            words: words.into(),
            icon: icon.into(),
            colour: None,
            memory: false,
        };
        let mut all = vec![
            Thing { memory: true, ..thing("memory", "What's eating memory", "Running now", "Show", "ram slow leak task manager processes using", "memory-stick") },
        ];
        if !PRIVATE_BUILD { return all; }
        all.push(thing("off", "Lights off", "Rocker", "Turn off", "rgb dark keyboard turn", "lightbulb-off"));
        for (name, look) in self.engine.settings().unwrap_or_default().looks.iter() {
            let one = thing(&format!("look:{name}"), &format!("{name} look"), "Rocker", "Put on", "lights colour rgb", "palette");
            all.push(Thing { colour: first_colour(look), ..one });
        }
        all
    }

    fn run(&self, id: &str) -> std::result::Result<(), String> {
        match id {
            "off" if PRIVATE_BUILD => failed(self.engine.lights_off()),
            "memory" => {
                let ours = std::env::current_exe().map_err(|e| e.to_string())?;
                Command::new(ours).args(["--window", "pc"]).spawn().map(drop).map_err(|e| e.to_string())
            }
            _ => match id.strip_prefix("look:") {
                Some(name) if PRIVATE_BUILD => failed(self.engine.use_look(name)),
                _ => Err("that's not one of Rocker's own things any more".into()),
            },
        }
    }

    fn memory(&self) -> Option<Memory> {
        self.memory.lock().ok()?.clone()
    }

    fn start_visibility(&self, shown: bool) {
        crate::tray::start_visibility(shown);
    }
}

/// The same figures the This PC page would show, without what no app can be blamed for.
pub fn memory_of(s: &Snapshot) -> Memory {
    let gb = |bytes: u64| bytes as f64 / 1_073_741_824.0;
    let apps = s.apps.iter().filter(|a| a.kind != Kind::Shared).take(12);
    Memory {
        apps: apps.map(|a| (a.name.clone(), (a.using.memory >> 20) as u32)).collect(),
        in_use: format!("{:.1} of {:.1} GB", gb(s.totals.memory_used), gb(s.totals.memory)),
    }
}

struct ClipLog(Arc<Engine>);

impl desk_clipboard::Host for ClipLog {
    fn log(&self, line: &str) {
        self.0.log().line(line);
    }
}

/// What he copies is locked with his sign-in, and it still mustn't end up in a backup, where something he deleted would
/// live on. The installed program's folder of his is left out of his backup, and the project's isn't. So it only starts
/// in the installed copy, or in a test's own folder.
fn may_keep_clips() -> bool {
    desk_control::fake::folder().is_some() || desk_control::place::protected()
}

fn start_clips(engine: &Arc<Engine>) -> Option<Clipboard> {
    if !may_keep_clips() {
        return None;
    }
    let folder = engine.home().join("clips");
    let log = Arc::new(ClipLog(engine.clone()));
    #[cfg(not(feature = "released"))]
    if desk_control::fake::folder().is_some() {
        use desk_clipboard::win::{Back, Station};

        // A private Windows station also moves every popup off the test desktop.
        // UI checks keep the real picker and settings but have no clipboard I/O.
        struct Isolated;
        impl desk_clipboard::Doer for Isolated {
            fn put(&self, _: Back) -> std::result::Result<(), String> {
                Err("Copy disabled in the UI fixture".into())
            }
            fn paste(&self, _: isize) -> std::result::Result<(), String> {
                Err("Paste disabled in the UI fixture".into())
            }
            fn turn(&self, _: bool) {}
        }
        if std::env::var_os("DESK_CONTROL_CLIPBOARD_UI").is_some() || std::env::var_os("DESK_CONTROL_OWN_CLIPBOARD").is_none() {
            return Some(Clipboard::with_doer(&folder, log, Arc::new(Isolated)));
        }
        // Retention and timing checks still use the Windows listener, always on
        // its own station. On failure never fall back to the user's clipboard.
        let station = desk_search::stage::start().and_then(|_| {
            std::thread::spawn(Station::new).join().map_err(|_| "its thread stopped".to_string())?
        });
        return station.map(|s| Clipboard::start_in(&folder, log, Some(s)))
            .inspect_err(|e| engine.log().line(&format!("FAILED clipboard: {e}"))).ok();
    }
    Some(Clipboard::start(&folder, log))
}

/// Switch clipboard history on before the tray has started, for install.ps1. It keeps what he copies for as long as it did.
pub fn turn_clips_on(engine: &Arc<Engine>) -> Result<()> {
    save_clipboard_opt_in(&engine.home().join("clips"), || {
        let Some(clips) = start_clips(engine) else { return false };
        clips.core().keeper.change(|s| s.on = true);
        clips.stop();
        true
    })
}

// The running preference changes even if the write failed. Check what the
// next tray and the console will actually read after the helper has stopped.
fn save_clipboard_opt_in(folder: &std::path::Path, save: impl FnOnce() -> bool) -> Result<()> {
    if !save() || !desk_clipboard::keep::Settings::enabled_in(folder) {
        return Err(desk_control::error::Error::Settings("Couldn't confirm that clipboard history was turned on.".into()));
    }
    Ok(())
}

#[cfg(test)]
mod clipboard_install_tests {
    use super::save_clipboard_opt_in;
    use std::fs;

    #[test]
    fn installer_requires_a_saved_opt_in() {
        let folder = std::env::temp_dir().join(format!("rocker-install-clipboard-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let file = folder.join("settings.txt");
        assert!(save_clipboard_opt_in(&folder, || true).is_err());
        fs::write(&file, "on=0\nkeep=7\n").unwrap();
        assert!(save_clipboard_opt_in(&folder, || true).is_err());
        save_clipboard_opt_in(&folder, || {
            fs::write(&file, "on=1\nkeep=7\n").unwrap();
            true
        }).unwrap();
        assert!(save_clipboard_opt_in(&folder, || false).is_err());
        fs::write(file.with_extension("off"), "on=0\n").unwrap();
        assert!(save_clipboard_opt_in(&folder, || true).is_err());
        fs::remove_file(file.with_extension("off")).unwrap();
        fs::remove_file(file).unwrap();
        fs::remove_dir(folder).unwrap();
    }
}

/// The microphone's icon, its panel, its shortcut, and what goes with them. In a test, all of it runs on made-up microphones,
/// and only writes down what it would have taken, shown, or played.
fn start_mic(engine: &Arc<Engine>, tray: HWND) -> Screens {
    let to = engine.clone();
    let log: desk_mic::Log = Arc::new(move |line| to.log().line(line));
    let inner = Joined::new(log.clone(), engine.home());
    Screens::start(log, engine.home(), Some(Box::new(crate::tray::dock_session::MicObserver { inner, tray: tray as isize })))
}

pub struct Helpers {
    window: HWND,
    engine: Arc<Engine>,
    pub memory: LastMemory,
    search: Option<Search>,
    search_shortcut: bool,
    dock: bool,
    space: Option<Peek>,
    clips: Option<Clipboard>,
    mic: Option<Screens>,
    /// Shortcuts another program has.
    waiting: Vec<Shortcut>,
}

impl Helpers {
    /// `window` hears about the shortcuts, and has to be this thread's own.
    pub fn start(window: HWND, engine: Arc<Engine>, memory: LastMemory) -> Helpers {
        let clips = start_clips(&engine);
        // Its first opening would start the window toolkit, and that's the slowest part of it. The search does this itself.
        if clips.as_ref().is_some_and(Clipboard::is_on) {
            Search::warm_up();
        }
        let mut h = Helpers { window, engine, memory, search: None, search_shortcut: false, dock: false, space: None, clips, mic: None, waiting: vec![] };
        if h.clips.is_some() {
            h.take_or_wait(CTRL_ALT_V);
        }
        h.settings_changed();
        h
    }

    /// The answer to why not is one of Windows' error numbers.
    fn take(&self, s: &Shortcut) -> std::result::Result<(), u32> {
        let log = |line: String| self.engine.log().line(&line);
        let (mut with, mut key) = (s.with, s.key);
        // A test must never take a shortcut he's using, not even from another desktop.
        if desk_control::fake::folder().is_some() {
            if std::env::var_os("DESK_CONTROL_OWN_KEYS").is_none() {
                log(format!("would take the shortcut {}", s.name));
                return Ok(());
            }
            (with, key) = (MOD_CONTROL | MOD_ALT | MOD_SHIFT, s.test as u32);
        }
        if unsafe { RegisterHotKey(self.window, s.id as i32, with | MOD_NOREPEAT, key) } == 0 {
            return Err(unsafe { GetLastError() });
        }
        log(format!("ok the shortcut {} is ours", s.name));
        Ok(())
    }

    /// False when it isn't ours yet. PowerToys Run has Alt+Space until it's closed, and it can start before us or after. So one
    /// that's taken is asked for until it's ours, and nobody has to start anything again.
    fn take_or_wait(&mut self, s: Shortcut) -> bool {
        let Err(why) = self.take(&s) else { return true };
        self.engine.log().line(&match why {
            ERROR_HOTKEY_ALREADY_REGISTERED => format!("skipped the shortcut {} for now: another program has it", s.name),
            e => format!("FAILED the shortcut {}: Windows error {e}", s.name),
        });
        self.waiting.push(s);
        unsafe { SetTimer(self.window, KEYS_AGAIN, AGAIN, None) };
        false
    }

    pub fn ask_for_shortcuts(&mut self) {
        let mut waiting = std::mem::take(&mut self.waiting);
        // The primary is queued first. If both free up together, don't take the spare.
        let mut search_ready = false;
        waiting.retain(|s| {
            if s.id == SEARCH_MEANWHILE && search_ready {
                return false;
            }
            let ours = self.take(s).is_ok();
            if ours && s.id == SEARCH {
                search_ready = true;
                unsafe { UnregisterHotKey(self.window, SEARCH_MEANWHILE as i32) };
            }
            !ours
        });
        if waiting.is_empty() {
            unsafe { KillTimer(self.window, KEYS_AGAIN) };
        }
        self.waiting = waiting;
    }

    fn let_go(&mut self, id: usize) {
        self.waiting.retain(|s| s.id != id);
        unsafe { UnregisterHotKey(self.window, id as i32) };
    }

    /// Start or stop the search, the preview, and the microphone's icon, whichever the settings say now.
    pub fn settings_changed(&mut self) {
        // A file that can't be read for a moment changes nothing.
        let Ok(settings) = self.engine.settings() else { return };
        // In a test it would hear his real keys.
        let space = settings.space_preview && desk_control::fake::folder().is_none();
        if space && self.space.is_none() {
            let engine = self.engine.clone();
            self.space = Some(Peek::start(move |line| engine.log().line(line)));
        } else if !space && let Some(peek) = self.space.take() {
            peek.stop();
        }
        // A mute outlives everything here, so for as long as ours is on, there's an icon to end it with.
        let mic = settings.mic || left_muted(self.engine.home());
        if mic && self.mic.is_none() {
            self.mic = Some(start_mic(&self.engine, self.window));
        } else if !mic {
            if self.mic.take().is_some() {
                crate::tray::dock_session::clear_mic();
                unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(self.window, crate::tray::dock_session::DOCK_STATUS, 1, 0); }
            }
        }
        if self.search_shortcut != settings.search {
            self.search_shortcut = settings.search;
            if settings.search {
                if !self.take_or_wait(ALT_SPACE) {
                    self.take_or_wait(CTRL_ALT_SPACE);
                }
            } else {
                [SEARCH, SEARCH_MEANWHILE].into_iter().for_each(|id| self.let_go(id));
            }
        }
        self.need_search();
    }

    pub fn set_dock(&mut self, on: bool) {
        self.dock = on;
        self.need_search();
    }

    fn need_search(&mut self) {
        let wanted = self.search_shortcut || self.dock;
        if wanted && self.search.is_none() {
            let things = Things { engine: self.engine.clone(), memory: self.memory.clone() };
            self.search = Some(start_search(self.engine.home(), Arc::new(things)));
        } else if !wanted && let Some(search) = self.search.take() {
            search.stop();
        }
    }

    /// Whether there's a search to open, for its shortcut or for the dock.
    pub fn can_search(&self) -> bool {
        self.search.is_some()
    }

    /// What the panel's line for the search says at its end: the shortcut that opens it now, or that it's off. The window asks
    /// for the same words, by their place in SEARCH_WORDS.
    pub fn search_words(&self) -> &'static str {
        if !self.can_search() {
            "Off"
        } else if !self.search_shortcut {
            ""
        } else if !self.waiting.iter().any(|s| s.id == SEARCH) {
            "Alt Space"
        } else if !self.waiting.iter().any(|s| s.id == SEARCH_MEANWHILE) {
            "Ctrl Alt Space"
        } else {
            NO_SHORTCUT
        }
    }

    pub fn start_menu(&self) {
        self.search.iter().for_each(Search::open);
    }

    /// One of the shortcuts. It has to happen right here: Windows only lets a program take the keyboard straight after.
    pub fn pressed(&self, id: usize) {
        match id {
            SEARCH | SEARCH_MEANWHILE if self.search_shortcut => self.start_menu(),
            SEARCH | SEARCH_MEANWHILE => {},
            CLIPS => self.clips.iter().for_each(Clipboard::open),
            _ => {}
        }
    }

    /// Whether this tool is switched on: the search, or clipboard history.
    pub fn has(&self, id: usize) -> bool {
        match id {
            SEARCH => self.search_shortcut,
            CLIPS => self.clips.is_some(),
            _ => false,
        }
    }

    pub fn has_mic(&self) -> bool {
        self.mic.is_some()
    }

    pub fn open_mic(&self) {
        self.mic.iter().for_each(|m| m.handle().open_panel());
    }

    pub fn devices_changed(&self) {
        self.search.iter().for_each(Search::devices_changed);
    }

    /// Forget what he's opened from the search.
    pub fn forget(&self) {
        if let Some(Err(e)) = self.search.as_ref().map(Search::forget) {
            self.engine.log().line(&format!("FAILED search: it couldn't forget: {e}"));
        }
    }

    /// Before the program ends: close their windows, and save what's on its way.
    pub fn stop(&mut self) {
        [SEARCH, SEARCH_MEANWHILE, CLIPS].into_iter().for_each(|id| self.let_go(id));
        self.mic = None;
        if let Some(peek) = self.space.take() {
            peek.stop();
        }
        if let Some(search) = self.search.take() {
            search.stop();
        }
        if let Some(clips) = self.clips.take() {
            clips.stop();
        }
    }
}
