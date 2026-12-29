//! The search and clipboard history, which live in the tray's own process so a shortcut opens them at once. Both have
//! their own threads, asleep until they're needed. A search that's switched off isn't started at all.

use std::sync::{Arc, Mutex};

use desk_clipboard::Clipboard;
use desk_control::PRIVATE_BUILD;
use desk_control::engine::{Engine, Outcome};
use desk_control::error::Result;
use desk_control::look::{Colour, Effect, Look, LightId};
use desk_control::pc::apps::Kind;
use desk_control::pc::Snapshot;
use desk_mic::extras::pick::{self, Pressed};
use desk_mic::extras::shortcut::Shortcut as Keys;
use desk_mic::extras::Joined;
use desk_mic::screens::{Screens, left_muted};
use desk_search::peek::Peek;
use desk_search::{Config, Memory, Search, Thing};
use windows_sys::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, GetLastError, HWND};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use crate::tray::{KEYS_AGAIN, WIN_V_CHECK, WIN_V_TIMER, dock_session};
use desk_control::win_v::{self, Hook, WinV};
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

#[cfg(not(feature = "released"))]
pub(crate) mod search_fixture;

// The existing tray timer schedules at most one job on Start's loop.
// A frozen window must never collect a queue of heartbeat messages.
fn probe_start() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static PENDING: AtomicBool = AtomicBool::new(false);
    if PENDING.swap(true, Ordering::AcqRel) { return; }
    if desk_search::stage::run(|| {
        win_v::start_beat();
        PENDING.store(false, Ordering::Release);
    }).is_err() {
        PENDING.store(false, Ordering::Release);
    }
}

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
/// The next sound output, once he's picked keys for it.
const OUTPUT: usize = 5;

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
pub const SEARCH_WORDS: [&str; 5] = ["", "Off", "Alt+Space", "Ctrl+Alt+Space", NO_SHORTCUT];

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
                crate::tray::ask("pc"); // the tray keeps track of the window, so it's the one that opens it
                Ok(())
            }
            _ => match id.strip_prefix("look:") {
                Some(name) if PRIVATE_BUILD => failed(self.engine.use_look(name)),
                _ => Err("This Rocker action is no longer available.".into()),
            },
        }
    }

    fn memory(&self) -> Option<Memory> {
        self.memory.lock().ok()?.clone()
    }

    fn start_visibility(&self, shown: bool) {
        crate::tray::start_visibility(shown);
        if !shown { crate::pickers::search_changed(); }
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

struct ClipLog(Arc<Engine>, isize);

impl desk_clipboard::Host for ClipLog {
    fn log(&self, line: &str) {
        self.0.log().line(line);
    }

    fn rows_changed(&self) {
        crate::pickers::changed();
    }

    fn history_changed(&self) {
        self.rows_changed();
        if self.1 != 0 {
            // SAFETY: a notification without pointers to the tray which owns this clipboard.
            unsafe { PostMessageW(self.1 as HWND, WIN_V_CHECK, 0, 0) };
        }
    }
}

/// What he copies is locked with his sign-in, and it still mustn't end up in a backup, where something he deleted would
/// live on. The installed program's folder of his is left out of his backup, and the project's isn't. So it only starts
/// in the installed copy, or in a test's own folder.
fn may_keep_clips() -> bool {
    desk_control::fake::folder().is_some() || desk_control::place::protected()
}

fn start_clips(engine: &Arc<Engine>, window: HWND) -> Option<Clipboard> {
    if !may_keep_clips() {
        return None;
    }
    let folder = engine.home().join("clips");
    let log = Arc::new(ClipLog(engine.clone(), window as isize));
    #[cfg(not(feature = "released"))]
    if desk_control::fake::folder().is_some() {
        use desk_clipboard::win::{Back, Station};

        if engine.home().join("picker-fixture.txt").is_file() {
            return Some(search_fixture::history(&folder, log));
        }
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
        let Some(clips) = start_clips(engine, std::ptr::null_mut()) else { return false };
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
    win_v: Option<WinV>,
    shortcut: Option<Hook>,
    win_v_active: bool,
    start_active: bool,
    start_ready: bool,
    dock_frame: bool,
    game_check: Option<(u32, std::time::Instant, bool)>,
    checked_backup: bool,
    win_v_error: Option<String>,
    #[cfg(not(feature = "released"))]
    chord: desk_control::win_v::Chord,
    /// The keys that switch the sound output, and whether Windows gave them to us.
    output: (Option<Keys>, bool),
    /// Follows the microphones for the red lights while there's no icon to do it.
    ears: Option<desk_mic::Mics>,
    /// Shortcuts another program has.
    waiting: Vec<Shortcut>,
}

impl Helpers {
    /// `window` hears about the shortcuts, and has to be this thread's own.
    pub fn start(window: HWND, engine: Arc<Engine>, memory: LastMemory) -> Helpers {
        let win_v = may_keep_clips().then(|| WinV::new(engine.home()));
        Helpers {
            window, engine, memory, search: None, search_shortcut: false, dock: false, space: None, clips: None, mic: None,
            win_v, shortcut: None, win_v_active: false, start_active: false, start_ready: false, dock_frame: false,
            game_check: None, checked_backup: false, win_v_error: None, output: (None, false), ears: None, waiting: vec![],
            #[cfg(not(feature = "released"))]
            chord: Default::default(),
        }
    }

    /// Everything that reads the disk. Rocker's taskbar is a program of its own, so it's started before this, and the two load
    /// side by side. After a restart of Windows that's most of the wait.
    pub fn begin(&mut self) {
        self.clips = start_clips(&self.engine, self.window);
        // Its first opening would start the window toolkit, and that's the slowest part of it. The search does this itself.
        if self.clips.as_ref().is_some_and(Clipboard::is_on) {
            Search::warm_up();
        }
        if self.clips.is_some() {
            self.take_or_wait(CTRL_ALT_V);
        }
        self.settings_changed();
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
        self.check_win_v();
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
        self.need_mic(settings.mic, settings.red_listening);
        self.output_keys(settings.output_keys.as_deref().and_then(Keys::read).filter(|k| k.may_be_ours().is_ok()));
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

    /// Have these switch the sound output from now on, or none.
    fn output_keys(&mut self, keys: Option<Keys>) {
        if self.output.0 == keys && (self.output.1 || keys.is_none()) {
            return;
        }
        if self.output.1 {
            unsafe { UnregisterHotKey(self.window, OUTPUT as i32) };
        }
        let ours = keys.is_some_and(|k| {
            // A test must never take keys he's using, not even from another desktop.
            if desk_control::fake::folder().is_some() {
                self.engine.log().line(&format!("would take the shortcut {k}"));
                return true;
            }
            let with = [(k.ctrl, MOD_CONTROL), (k.alt, MOD_ALT), (k.shift, MOD_SHIFT)].into_iter().filter(|(on, _)| *on).fold(MOD_NOREPEAT, |all, (_, m)| all | m);
            let took = unsafe { RegisterHotKey(self.window, OUTPUT as i32, with, k.key as u32) } != 0;
            self.engine.log().line(&format!("{} the shortcut {k}{}", if took { "ok" } else { "skipped" }, if took { " is ours" } else { ": another program has it" }));
            took
        });
        self.output = (keys, ours);
    }

    /// Ask him which keys, in a small window of its own. What he picks is saved, and then the settings are read again.
    pub fn pick_output_keys(&mut self) {
        // Pressing the ones he has would switch the sound, and never reach that window.
        let now = self.output.0;
        self.output_keys(None);
        let (engine, window) = (self.engine.clone(), self.window as isize);
        let save = move |keys: Option<Keys>| {
            engine.edit_settings(|s| s.output_keys = keys.map(|k| k.to_string())).map_err(|_| "That couldn't be saved".to_string())
        };
        let try_it = move |pressed: Option<Pressed>| match pressed {
            Some(Pressed::Shortcut(k)) if desk_control::fake::folder().is_none() && !desk_mic::extras::hands::is_free(&k) => {
                Err(format!("Another program has {k}. Try other keys"))
            }
            Some(Pressed::Shortcut(k)) => save(Some(k)),
            Some(Pressed::Remove) => save(None),
            _ if now.is_none() => Err("Press the keys you want, or Esc".into()),
            _ => Ok(()),
        };
        // Whatever he did, the settings say what's so now.
        let closed = move |_| crate::tray::settings_changed(window);
        if let Err(why) = pick::open(pick::What::Output, now.map(|k| k.on_button()).unwrap_or_default(), try_it, closed) {
            self.engine.log().line(&format!("FAILED the sound output's shortcut: {why}"));
            self.output_keys(now);
        }
    }

    pub fn check_win_v(&mut self) {
        win_v::beat();
        let Some(choice) = &self.win_v else { return };
        let clips = choice.on() && self.clips.as_ref().is_some_and(|c| c.ready() && c.is_on());
        let start = self.dock && self.dock_frame && self.start_ready && self.can_search();
        let wanted = clips || start;
        // The timer exists only while opted in. A game can start or end without a foreground change.
        // SAFETY: the window and this timer number belong to this thread.
        let watching = unsafe {
            if wanted { SetTimer(self.window, WIN_V_TIMER, 1000, None) != 0 }
            else { KillTimer(self.window, WIN_V_TIMER); false }
        };
        let fake = desk_control::fake::folder();
        if !watching { self.game_check = None; }
        let in_charge = start && crate::tray::dock_in_charge();
        let take = watching && (clips || in_charge) && match &fake {
            Some(folder) => !folder.join("game.running").exists(),
            None if crate::tray::full_screen() => {
                self.game_check = None;
                false
            }
            None => {
                let pid = crate::tray::front_process();
                // A process snapshot is much dearer than checking the front window. Refresh at once on
                // switching apps, and catch background launches every five seconds.
                match self.game_check {
                    Some((last, at, game)) if last == pid && at.elapsed().as_secs() < 5 => !game,
                    _ => {
                        let game = desk_ram::games::running().is_some();
                        self.game_check = Some((pid, std::time::Instant::now(), game));
                        !game
                    }
                }
            }
        };
        let clips = take && clips;
        let start = take && in_charge;
        if start {
            #[cfg(not(feature = "released"))]
            let silent = fake.as_ref().is_some_and(|folder| folder.join("start.silent").is_file());
            #[cfg(feature = "released")]
            let silent = false;
            if !silent { probe_start(); }
        }
        if self.shortcut.as_ref().is_some_and(|h| !h.alive()) {
            self.shortcut = None;
        }
        let flags = u8::from(clips) * win_v::CLIPS | u8::from(start) * win_v::START;
        if self.win_v_active == clips && self.start_active == start && self.win_v_error.is_none()
            && (fake.is_some() || self.shortcut.is_some()) && flags != 0 {
            return;
        }
        let before = (self.win_v_active, self.start_active);
        let mut apply = || -> Result<()> {
            if flags == 0 { self.shortcut = None; }
            else if let Some(h) = &self.shortcut { h.enable(flags); }
            else if fake.is_none() {
                self.shortcut = Some(Hook::start(self.window, crate::tray::CLIPS, crate::tray::WIN_START, flags)?);
            }
            self.start_active = start;
            if clips && !self.win_v_active { choice.pause_windows()?; }
            if !clips && (self.win_v_active || self.win_v_error.is_some() || !self.checked_backup) { choice.restore()?; }
            self.checked_backup = true;
            self.win_v_active = clips;
            Ok(())
        };
        if let Err(e) = apply() {
            // A clipboard setting error shouldn't take down Start.
            self.start_active = start && (fake.is_some() || self.shortcut.is_some());
            if self.start_active {
                if let Some(h) = &self.shortcut { h.enable(win_v::START); }
            } else { self.shortcut = None; }
            self.win_v_active = false;
            let problem = match choice.restore() {
                Ok(()) => e.to_string(),
                Err(undo) => format!("{e}. Windows history couldn't be restored: {undo}"),
            };
            if self.win_v_error.as_ref() != Some(&problem) {
                self.engine.log().line(&format!("FAILED Windows shortcuts: {problem}"));
                self.win_v_error = Some(problem);
            }
        } else {
            self.win_v_error = None;
            if before.0 != self.win_v_active {
                self.engine.log().line(if self.win_v_active { "ok Win+V opens Rocker" } else { "ok Win+V released" });
            }
            if before.1 != self.start_active {
                self.engine.log().line(if self.start_active { "ok Windows key opens Rocker Start" } else { "ok Windows key released" });
            }
        }
    }

    #[cfg(not(feature = "released"))]
    pub fn try_history(&self, on: bool) {
        if desk_control::fake::on() && let Some(c) = &self.clips { c.turn(on); }
    }

    #[cfg(not(feature = "released"))]
    pub fn try_chord(&self, vk: usize, flags: isize) -> bool {
        if !desk_control::fake::on() { return false }
        let enabled = u8::from(self.win_v_active) * win_v::CLIPS | u8::from(self.start_active) * win_v::START;
        let held = |k| match k {
            VK_LWIN => flags & 1 != 0,
            VK_SHIFT => flags & 2 != 0,
            VK_CONTROL => flags & 4 != 0,
            VK_MENU => flags & 8 != 0,
            _ => false,
        };
        self.chord.route(win_v::live_shortcuts(enabled), vk as u32, flags as u32 & 0x80, held, |key| {
            let message = if key == VK_V { crate::tray::CLIPS } else { crate::tray::WIN_START };
            // SAFETY: exactly the message sent by the real shortcut. No input injection in tests.
            unsafe { PostMessageW(self.window, message, 0, 0) != 0 }
        })
    }

    pub fn set_dock(&mut self, on: bool) {
        if self.dock == on { return; }
        self.dock = on;
        self.start_ready = false;
        self.dock_frame = false;
        if !on { self.check_win_v(); }
        self.need_search();
        if let Ok(settings) = self.engine.settings() { self.need_mic(settings.mic, settings.red_listening); }
    }

    fn need_mic(&mut self, enabled: bool, red: bool) {
        // The dock replaces Windows' recording indicator for this session.
        // Keep the user's separate microphone preference unchanged.
        let wanted = self.dock || enabled || left_muted(self.engine.home());
        if wanted && self.mic.is_none() {
            self.mic = Some(start_mic(&self.engine, self.window));
        } else if !wanted && self.mic.take().is_some() {
            crate::tray::dock_session::clear_mic();
            dock_session::hears(self.window as isize, None);
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(self.window, crate::tray::dock_session::DOCK_STATUS, 1, 0); }
        }
        // In a test these are the made-up microphones, as they are for the icon.
        let ears = PRIVATE_BUILD && red && self.mic.is_none();
        if ears && self.ears.is_none() {
            let (to, window) = (self.engine.clone(), self.window as isize);
            let log: desk_mic::Log = Arc::new(move |line| to.log().line(line));
            // It keeps no list and changes nothing.
            self.ears = Some(desk_mic::Mics::start(log, Default::default(), false, move |now| dock_session::hears(window, Some(&now))));
        } else if !ears && self.ears.take().is_some() && self.mic.is_none() {
            dock_session::hears(self.window as isize, None);
        }
    }

    pub fn dock_drawn(&mut self) {
        if !self.dock || self.dock_frame { return }
        self.dock_frame = true;
        // A live process alone doesn't mean Start can accept a press. Wait for its window thread to answer.
        let window = self.window as isize;
        let _ = std::thread::Builder::new().name("Start ready".into()).spawn(move || {
            let _ = desk_search::stage::run(move || {
                win_v::start_beat();
                // SAFETY: no pointers, to the tray that started this dock.
                unsafe { PostMessageW(window as HWND, crate::tray::WIN_START_READY, 0, 0); }
            });
        });
    }

    pub fn start_ready(&mut self) {
        if self.dock && self.dock_frame {
            self.start_ready = true;
            self.check_win_v();
        }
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
            "Alt+Space"
        } else if !self.waiting.iter().any(|s| s.id == SEARCH_MEANWHILE) {
            "Ctrl+Alt+Space"
        } else {
            NO_SHORTCUT
        }
    }

    pub fn page_sources(&self) -> crate::pickers::Sources {
        crate::pickers::Sources {
            search: self.search.as_ref().map(|s| s.core().clone()),
            clips: self.clips.as_ref().map(|c| c.core().clone()),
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
            OUTPUT => {
                let engine = self.engine.clone();
                std::thread::spawn(move || {
                    let done = desk_tools::sound::next_output();
                    engine.log().line(&match &done {
                        Ok(name) => format!("ok the sound plays on {name} now"),
                        Err(why) => format!("FAILED switching the sound output: {why}"),
                    });
                    desk_mic::extras::sign::show_output(done, move |line| engine.log().line(line));
                });
            }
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
        if let Some(mic) = &self.mic {
            if self.dock { mic.handle().open_from_dock(); } else { mic.handle().open_panel(); }
        }
    }

    pub fn devices_changed(&self) {
        self.search.iter().for_each(Search::devices_changed);
    }

    /// Forget what he's opened from the search.
    pub fn forget(&self) {
        if let Some(Err(e)) = self.search.as_ref().map(Search::forget) {
            self.engine.log().line(&format!("FAILED search: it couldn't forget: {e}"));
        } else {
            crate::pickers::search_changed();
        }
    }

    pub fn release_win_v(&mut self) {
        self.shortcut = None;
        self.win_v_active = false;
        self.start_active = false;
        if let Some(choice) = self.win_v.take() && let Err(e) = choice.restore() {
            self.engine.log().line(&format!("FAILED restoring Windows clipboard history: {e}"));
        }
    }

    /// Before the program ends: close their windows, and save what's on its way.
    pub fn stop(&mut self) {
        self.release_win_v();
        [SEARCH, SEARCH_MEANWHILE, CLIPS].into_iter().for_each(|id| self.let_go(id));
        self.output_keys(None);
        (self.mic, self.ears) = (None, None);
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
