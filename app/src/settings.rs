//! One readable JSON file, replaced whole so a crash can't leave half of one.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use rocker_theme::Chosen;
use serde::{Deserialize, Serialize};

use crate::aura::Order;
use crate::error::{Error, Result};
use crate::look::{Colour, Effect, Light, LightId, Look, Looks};
use crate::tune::Tune;

const FILE: &str = "settings.json";
const OLD_FILE: &str = "profile.json";
const KEEP_COLOURS: usize = 7;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The look in use, which `apply` puts back.
    #[serde(default)]
    pub look: Option<String>,
    #[serde(default)]
    pub looks: Looks,
    #[serde(default)]
    pub mouse: Option<MouseSettings>,
    /// The colour he picked last for each light. The board can't be asked what it's showing, and the
    /// others only know the corrected bytes they were sent.
    #[serde(default)]
    pub last: Look,
    /// What each light was doing before it was switched off, for switching it back on.
    #[serde(default, skip_serializing_if = "Look::is_empty")]
    pub before_off: Look,
    /// What the keyboard and mousemat had before they took the theme's accent, for when they stop following it.
    #[serde(default, skip_serializing_if = "Look::is_empty")]
    pub before_accent: Look,
    /// Where `last` used to be, for the board alone. Read, then left out of the next save.
    #[serde(default, skip_serializing)]
    board_last_sent: Option<Light>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tune: BTreeMap<LightId, Tune>,
    /// The colour order of the strip on each of the board's headers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orders: Vec<Order>,
    /// Colours he's kept, and the last few he used, newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved: Vec<Colour>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<Colour>,
    /// Start with Windows, in the tray, and put the lights back. install.ps1 adds the task that does it.
    #[serde(default = "yes")]
    pub sign_in: bool,
    /// Lights off while the PC is locked, and back after.
    #[serde(default)]
    pub lock_off: bool,
    /// They're off because it's locked now. Kept here so a restart while it's locked can still put them back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// The keyboard and mousemat go red for as long as an app hears him through a microphone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub red_listening: bool,
    /// They're red because of that now. Kept here so Rocker starting again can still put them back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub red_now: bool,
    /// The keys that send all sound to the next output, as "Ctrl+Alt+O". None until he sets some.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_keys: Option<String>,
    /// The memory lights have a colour waiting for a game to close. The tray sends it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ram_waits: bool,
    /// Stay by the clock when the window closes.
    #[serde(default = "yes")]
    pub stay: bool,
    /// The search, opened with Alt+Space. While it's off, nothing of it runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub search: bool,
    /// Space on a file in File Explorer shows what's in it. While it's off, nothing of it runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub space_preview: bool,
    /// The microphone's own icon by the clock, with who's listening and one switch that mutes every microphone. While it's off,
    /// nothing of it runs.
    #[serde(default)]
    pub mic: bool,
    /// Allow Steam to exit gracefully after its window has stayed closed and its work is finished.
    /// An older profile without the switch never granted permission to exit another program.
    #[serde(default)]
    pub steam_leaves: bool,
    /// The colours, light or dark, and the text size, for every window.
    #[serde(default, skip_serializing_if = "is_usual")]
    pub theme: Chosen,
    /// Offer the effects nobody has seen on the real devices yet (`LightId::untried`). There's no switch for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub try_effects: bool,
    /// How much of This PC's height the list has, once he's dragged it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_share: Option<f32>,
    /// Optional local report for the Watch button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_file: Option<PathBuf>,
    /// The folder the weekly scan saves in, for the Disk tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_scans: Option<PathBuf>,
    /// Show the Apps tab. It's off until its dates are better than Windows' own page, and there's no switch for it. The tray
    /// notes what he opens either way, because that's where the dates come from.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub apps_page: bool,
    /// What prints the agents' jobs, as a program and its words. Without it, chats go by the folder they work in.
    /// Decision (26 Dec 2026): a setting that names a program to run is only in a build that asks for it, with
    /// `--features jobs`. Any other build has no such setting, and refuses a file that has one.
    #[cfg(feature = "jobs")]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs_command: Vec<String>,
}

fn is_usual(theme: &Chosen) -> bool {
    *theme == Chosen::default()
}

fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Settings {
        serde_json::from_str("{}").expect("every setting has a default")
    }
}

/// How one light should be driven.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Setup {
    pub tune: Tune,
    pub orders: Vec<Order>,
}

impl Settings {
    /// Older private profiles may hide Apps. Keep that preference intact for rollback.
    pub fn show_apps(&self) -> bool {
        !crate::PRIVATE_BUILD || self.apps_page
    }

    pub fn setup(&self, id: LightId) -> Setup {
        Setup { tune: self.tune.get(&id).copied().unwrap_or_default(), orders: self.orders.clone() }
    }

    pub fn set_tune(&mut self, id: LightId, tune: Tune) {
        if tune.is_neutral() { self.tune.remove(&id) } else { self.tune.insert(id, tune) };
    }

    /// This light was just given something new. If that left its brightness alone, it's still the one it had.
    pub fn now_showing(&mut self, id: LightId, mut light: Light) {
        light.brightness = light.brightness.or(self.last.get(id).and_then(|l| l.brightness));
        if light.effect != Effect::Off {
            self.before_off.set(id, None);
        } else if let Some(was) = self.last.get(id).filter(|l| l.effect != Effect::Off) {
            self.before_off.set(id, Some(was.clone()));
        }
        self.last.set(id, Some(light));
    }

    /// Everything that's known was switched off from here.
    pub fn all_off(&self) -> bool {
        let mut known = LightId::ALL.into_iter().filter_map(|id| self.last.get(id)).peekable();
        known.peek().is_some() && known.all(|l| l.effect == Effect::Off)
    }

    /// What switching back on should show. A light with no memory of its own follows the others.
    pub fn lights_on(&self) -> Look {
        let before = |id| self.before_off.get(id);
        let look = self.look.as_ref().and_then(|n| self.looks.get(n));
        let usual = |id| look.and_then(|l| l.get(id)).filter(|l| l.effect != Effect::Off).cloned();
        let shared = LightId::ALL.into_iter().filter_map(before).find(|l| matches!(l.effect, Effect::Solid(_))).cloned();
        let shared = shared.or(self.recent.first().map(|c| Light { effect: Effect::Solid(*c), brightness: Some(100) }));
        let mut on = Look::default();
        for id in LightId::ALL {
            let light = before(id).cloned().or(shared.clone()).or_else(|| usual(id));
            on.set(id, light.or(Some(Light { effect: Effect::Solid(Colour(0xFF, 0xFF, 0xFF)), brightness: Some(100) })));
        }
        on
    }

    /// A colour he just picked, so it can be found again.
    pub fn used(&mut self, colour: Colour) {
        if !self.saved.contains(&colour) {
            self.recent.retain(|c| *c != colour);
            self.recent.insert(0, colour);
            self.recent.truncate(KEEP_COLOURS);
        }
    }

    /// Keep a colour, or let it go if it was kept.
    pub fn keep(&mut self, colour: Colour) {
        if self.saved.contains(&colour) {
            self.saved.retain(|c| *c != colour);
        } else {
            self.saved.insert(0, colour);
            self.saved.truncate(KEEP_COLOURS);
            self.recent.retain(|c| *c != colour);
        }
    }

    /// What this light should have now, as far as anyone knows.
    pub fn showing(&self, id: LightId) -> Option<&Light> {
        self.last.get(id).or_else(|| self.looks.get(self.look.as_ref()?)?.get(id))
    }

    /// What Undo can put back: everything he chose, and nothing the program only noticed.
    pub fn choices(&self) -> Settings {
        Settings { mouse: None, last: Look::default(), before_off: Look::default(), board_last_sent: None, recent: Vec::new(), locked: false, red_now: false, output_keys: None, ..self.clone() }
    }

    pub fn put_back_choices(&mut self, was: &Settings) {
        let now = std::mem::replace(self, was.clone());
        // The tray saves the output's keys, after its own window asked for them, so they aren't a step here either.
        (self.mouse, self.last, self.before_off, self.recent, self.locked, self.red_now, self.output_keys) =
            (now.mouse, now.last, now.before_off, now.recent, now.locked, now.red_now, now.output_keys);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MouseSettings {
    pub dpi: u16,
    pub rate: u16,
    /// True lets `apply` take the mouse over when it's running from its own memory.
    #[serde(default)]
    pub software_mode: bool,
}

/// The file desk.py uses.
#[derive(Deserialize)]
struct OldProfile {
    colour: String,
    mouse: Option<MouseSettings>,
}

impl OldProfile {
    fn into_settings(self) -> Result<Settings> {
        let effect = if self.colour.eq_ignore_ascii_case("off") {
            Effect::Off
        } else {
            Effect::Solid(Colour::parse(&self.colour)?)
        };
        let name = "Everyday".to_string();
        let mut looks = Looks::default();
        looks.put(&name, Look::all(Light { effect, brightness: Some(100) }));
        Ok(Settings {
            look: Some(name.clone()),
            looks,
            mouse: self.mouse,
            ..Settings::default()
        })
    }
}

/// Where the settings, log, and mouse backup live: his own folder for the installed program, the program's own folder for
/// any other copy, and a test's folder in a test. See place.rs.
pub fn find_home() -> PathBuf {
    if let Some(folder) = crate::fake::folder() {
        return folder;
    }
    let program = std::env::current_exe().unwrap_or_default();
    let home = crate::place::home_for(&program);
    // install.ps1 makes his folder. This is for a copy that was put in Program Files by hand.
    if home != home_of(&program) {
        let _ = fs::create_dir_all(&home);
    }
    home
}

/// The folder this program is in, and never one above it. Decision (26 Dec 2026): it used to take the first folder
/// at or above the program that had a settings file in it. A file left in any of those folders, by anyone, would
/// then have been his settings.
pub fn home_of(program: &Path) -> PathBuf {
    program.parent().unwrap_or(Path::new(".")).to_path_buf()
}

fn read<T: for<'a> Deserialize<'a>>(path: &Path) -> Result<Option<T>> {
    let text = match patiently(|| fs::read_to_string(path)) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::Settings(format!("can't read {}: {e}", path.display()))),
    };
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map(Some)
        .map_err(|e| Error::Settings(format!("{} has a mistake in it: {e}", path.display())))
}

/// A backup, a virus scan, or a script can have the file to itself for a moment, and Windows refuses it to everyone
/// else until that's over. So a refusal only counts once it has lasted.
fn patiently<T>(mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    const SHARING_VIOLATION: i32 = 32;
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        match attempt() {
            Err(e) if (e.kind() == ErrorKind::PermissionDenied || e.raw_os_error() == Some(SHARING_VIOLATION)) && Instant::now() < end => {
                sleep(Duration::from_millis(5));
            }
            done => return done,
        }
    }
}

pub fn load(home: &Path) -> Result<Settings> {
    if let Some(mut s) = read::<Settings>(&home.join(FILE))? {
        s.last.board = s.last.board.or(s.board_last_sent.take());
        return Ok(s);
    }
    match read::<OldProfile>(&home.join(OLD_FILE))? {
        Some(old) => old.into_settings(),
        None => Ok(Settings::default()),
    }
}

/// Put the settings in this file in with his, and leave the rest of his as they are. For install.ps1, so a new part comes up
/// switched on. Nothing is saved unless all of it makes sense.
pub fn add(home: &Path, from: &Path) -> Result<()> {
    let wrong = |e: serde_json::Error| Error::Settings(format!("{} has a mistake in it: {e}", from.display()));
    let more = read::<serde_json::Map<String, serde_json::Value>>(from)?.ok_or_else(|| Error::NotFound(format!("there's no {}", from.display())))?;
    let mut all = serde_json::to_value(load(home)?).expect("settings always turn into JSON");
    all.as_object_mut().expect("they're a list of names").extend(more);
    save(home, &serde_json::from_value(all).map_err(wrong)?)
}

/// Enable the microphone when this installation opts in and the account has never picked a value.
pub fn enable_mic_if_unset(home: &Path) -> Result<()> {
    let _lock = crate::session::Lock::take("settings")?;
    let saved = read::<serde_json::Map<String, serde_json::Value>>(&home.join(FILE))?;
    let mut settings = load(home)?;
    if !saved.is_some_and(|values| values.contains_key("mic")) {
        settings.mic = true;
        save(home, &settings)?;
    }
    Ok(())
}

pub fn save(home: &Path, settings: &Settings) -> Result<()> {
    let path = home.join(FILE);
    let temp = home.join(format!("{FILE}.{}.tmp", std::process::id()));
    let mut text = serde_json::to_string_pretty(settings).expect("settings always turn into JSON");
    text.push('\n');
    let written = File::create(&temp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|_| f.sync_all()))
        .and_then(|_| patiently(|| fs::rename(&temp, &path)));
    written.map_err(|e| {
        let _ = fs::remove_file(&temp);
        Error::Settings(format!("can't save {}: {e}", path.display()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("desk-control-test-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn apps_visibility_preserves_the_saved_choice() {
        let mut s = super::Settings::default();
        assert_eq!(s.show_apps(), !cfg!(feature = "jobs"));
        assert!(!s.apps_page);
        s.apps_page = true;
        assert!(s.show_apps());
    }

    #[test]
    fn migrating_old_settings_never_opts_into_closing_steam() {
        let home = folder("steam-choice");
        for (input, expected) in [(r#"{"stay":true}"#, false), (r#"{"steam_leaves":false}"#, false), (r#"{"steam_leaves":true}"#, true)] {
            fs::write(home.join(FILE), input).unwrap();
            enable_mic_if_unset(&home).unwrap();
            assert_eq!(load(&home).unwrap().steam_leaves, expected);
        }
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn waits_out_a_program_that_has_the_file_to_itself() {
        use std::os::windows::fs::OpenOptionsExt;
        let home = folder("held");
        let ours = Settings { look: Some("Everyday".into()), ..Settings::default() };
        save(&home, &Settings::default()).unwrap();
        for step in [&|| save(&home, &ours).unwrap(), &|| assert!(load(&home).unwrap() == ours)] as [&dyn Fn(); 2] {
            let held = fs::OpenOptions::new().read(true).share_mode(0).open(home.join(FILE)).unwrap();
            let end = std::thread::spawn(|| {
                sleep(Duration::from_millis(80));
                drop(held);
            });
            step();
            end.join().unwrap();
        }
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn an_install_adds_settings_and_keeps_his() {
        let home = folder("add");
        let mut s = Settings { lock_off: true, list_share: Some(0.4), ..Default::default() };
        save(&home, &s).unwrap();
        let more = home.join("more.json");
        fs::write(&more, r#"{"search": true, "disk_scans": "C:/scans"}"#).unwrap();
        add(&home, &more).unwrap();
        (s.search, s.disk_scans) = (true, Some("C:/scans".into()));
        assert_eq!(load(&home).unwrap(), s);
        fs::write(&more, r#"{"search": false, "serch": true}"#).unwrap();
        assert!(add(&home, &more).is_err());
        assert_eq!(load(&home).unwrap(), s, "a mistake changes nothing");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn settings_in_a_folder_above_the_program_are_never_his() {
        let top = folder("above");
        let own = top.join("a").join("b");
        fs::create_dir_all(&own).unwrap();
        for stray in [top.join(FILE), top.join("a").join(OLD_FILE)] {
            fs::write(stray, r#"{"look": "Stray"}"#).unwrap();
        }
        let home = home_of(&own.join("program.exe"));
        assert_eq!(home, own);
        assert_eq!(load(&home).unwrap(), Settings::default(), "the files above it weren't read");
        fs::remove_dir_all(top).unwrap();
    }

    /// The build that's given out has no setting that names a program to run.
    #[cfg(not(feature = "jobs"))]
    #[test]
    fn a_command_in_the_settings_is_refused() {
        let home = folder("command");
        fs::write(home.join(FILE), r#"{"jobs_command": ["calc.exe"]}"#).unwrap();
        let e = load(&home).unwrap_err().to_string();
        assert!(e.contains("jobs_command"), "{e}");
        fs::remove_dir_all(home).unwrap();
    }

    #[cfg(feature = "jobs")]
    #[test]
    fn his_build_keeps_the_jobs_command() {
        let home = folder("command");
        fs::write(home.join(FILE), r#"{"jobs_command": ["python", "jobs.py"]}"#).unwrap();
        let s = load(&home).unwrap();
        assert_eq!(s.jobs_command, ["python", "jobs.py"]);
        save(&home, &s).unwrap();
        assert_eq!(load(&home).unwrap(), s);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn reads_the_python_profile_the_first_time_then_its_own_file() {
        let home = folder("import");
        fs::write(home.join(OLD_FILE), r#"{"colour": "00DCFF", "mouse": {"dpi": 1250, "rate": 1000, "software_mode": false}}"#).unwrap();
        let mut s = load(&home).unwrap();
        let cyan = Light { effect: Effect::Solid(Colour(0, 0xDC, 0xFF)), brightness: Some(100) };
        assert_eq!(s.looks.get("Everyday"), Some(&Look::all(cyan)));
        assert_eq!(s.mouse.as_ref().unwrap().dpi, 1250);
        s.look = Some("Night".into());
        save(&home, &s).unwrap();
        assert_eq!(load(&home).unwrap(), s);
        assert_eq!(fs::read_dir(&home).unwrap().count(), 2, "no temp file left behind");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn the_first_version_of_the_file_still_reads() {
        let home = folder("old");
        fs::write(home.join(FILE), r#"{"look": null, "looks": {}, "mouse": null, "board_last_sent": {"effect": "solid", "colours": ["13589D"]}}"#).unwrap();
        let s = load(&home).unwrap();
        assert_eq!(s.last.board, Some(Light::solid(Colour(0x13, 0x58, 0x9D))));
        save(&home, &s).unwrap();
        assert_eq!(load(&home).unwrap(), s);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn switching_off_remembers_what_to_switch_back_on() {
        let mut s = Settings::default();
        assert!(!s.all_off(), "nothing is known yet");
        let pink = Light { effect: Effect::Solid(Colour(0xFF, 0x2F, 0xB3)), brightness: Some(60) };
        let wave = Light { effect: Effect::Wave(crate::look::Direction::Left, crate::look::Speed::Slow), brightness: Some(100) };
        let off = Light { effect: Effect::Off, brightness: None };
        s.now_showing(LightId::Keyboard, wave.clone());
        s.now_showing(LightId::Mousemat, pink.clone());
        for _ in 0..2 {
            LightId::ALL.into_iter().for_each(|id| s.now_showing(id, off.clone())); // twice off is still off
        }
        assert!(s.all_off());
        let on = s.lights_on();
        assert_eq!((on.keyboard, on.mousemat, on.board), (Some(wave.clone()), Some(pink.clone()), Some(pink)));
        s.now_showing(LightId::Keyboard, wave);
        assert!(!s.all_off() && s.before_off.keyboard.is_none());
        s.now_showing(LightId::Keyboard, Light::solid(Colour(1, 2, 3)));
        assert_eq!(s.last.keyboard.as_ref().unwrap().brightness, Some(100), "a colour alone leaves the brightness as it was");

        // A legacy profile saved while all lights were off has no remembered on state.
        let mut old = Settings { last: Look::all(off), recent: vec![Colour(0x45, 0x76, 0xB0)], ..Settings::default() };
        assert_eq!(old.lights_on().board.unwrap().effect, Effect::Solid(Colour(0x45, 0x76, 0xB0)));
        old.recent.clear();
        assert!(old.lights_on().keyboard.is_some_and(|l| l.effect != Effect::Off));
    }

    #[test]
    fn a_broken_file_is_named_and_kept() {
        let home = folder("broken");
        for bad in ["{\"look\": ", "{\"lok\": \"x\"}", "{\"board_last_sent\": {\"effect\": \"disco\"}}"] {
            fs::write(home.join(FILE), bad).unwrap();
            let e = load(&home).unwrap_err().to_string();
            assert!(e.contains(FILE) && e.contains("mistake"), "{e}");
            assert_eq!(fs::read_to_string(home.join(FILE)).unwrap(), bad);
        }
        fs::remove_dir_all(home).unwrap();
    }
}
