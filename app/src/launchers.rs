//! Launchers that leave once he's done with them. Closing Steam's window only hides it, and it has no setting for that. So
//! once a minute the tray looks, and when the window has been closed for two looks in a row, with no game, no download, and no
//! call, it asks Steam to exit with Valve's own `steam.exe -shutdown`
//! (https://developer.valvesoftware.com/wiki/Command_line_options_(Steam)). It never ends a program itself.
//!
//! Whatever can't be read counts as "something may be going on", and then nothing happens.
//!
//! Decision (26 Dec 2026): only Steam. The EA app and Rockstar's launcher have no documented way to be asked to exit, and
//! nothing says whether they're downloading, so a switch for them would do nothing. One that has both gets a part here like
//! [`Steam`], and a line in Setup.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use desk_control::engine::Engine;
use desk_control::fake;
use desk_control::pc::{Key, read};
use desk_control::pc::read::{RawProcess, wide};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW};

/// More than this read and written in a minute is work of some kind, whatever the log says. An idle one does next to nothing.
const QUIET: u64 = 20 << 20;

#[derive(Debug, PartialEq)]
enum Seen {
    /// It isn't running, or its window is open.
    InUse,
    /// Its window is closed, and this is still going on, or can't be ruled out.
    Busy(String),
    /// Nothing is. The process, and how much it has read and written so far.
    Done(Key, u64),
}

/// What the last looks came to.
#[derive(Default)]
struct Watch {
    /// It was done at the last look too.
    done: Option<(Key, u64)>,
    /// It's been asked already. Asking over and over would be nagging.
    asked: Option<Key>,
    said: String,
}

#[derive(Debug, PartialEq)]
enum Next {
    Nothing,
    Say(String),
    Ask,
}

fn still_quiet(previous: (Key, u64), now: (Key, u64)) -> bool {
    previous.0 == now.0 && now.1.checked_sub(previous.1).is_some_and(|delta| delta < QUIET)
}

fn total_io(mut readings: impl Iterator<Item = u64>) -> Option<u64> {
    readings.try_fold(0u64, u64::checked_add)
}

impl Watch {
    fn next(&mut self, seen: Seen) -> Next {
        let was = self.done.take();
        match seen {
            Seen::InUse => {
                *self = Watch::default();
                Next::Nothing
            }
            Seen::Busy(why) if self.said != why => {
                self.said = why.clone();
                Next::Say(format!("skipped Steam: its window is closed, and it stays because {why}"))
            }
            Seen::Busy(_) => Next::Nothing,
            Seen::Done(key, _) if self.asked == Some(key) => {
                const STAYED: &str = "it was asked to exit and hasn't";
                if self.said == STAYED {
                    return Next::Nothing;
                }
                self.said = STAYED.into();
                Next::Say("skipped Steam: it was asked to exit and is still there. It's left alone until its window has been open again".into())
            }
            Seen::Done(key, io) => {
                if was.is_some_and(|before| still_quiet(before, (key, io))) {
                    self.asked = Some(key);
                    return Next::Ask;
                }
                self.done = Some((key, io));
                Next::Nothing
            }
        }
    }
}

/// Where Steam is, and what it says about itself in the registry.
struct Steam {
    exe: PathBuf,
    process: u32,
    game: u32,
}

impl Steam {
    /// None when it isn't installed or isn't running. In a test, a file in the test's folder says it instead, so his own is
    /// never looked at.
    fn find() -> Option<Steam> {
        if let Some(folder) = fake::folder() {
            let text = fs::read_to_string(folder.join("steam.txt")).ok()?;
            let mut lines = text.lines();
            let (exe, process, game) = (lines.next()?.into(), lines.next()?.parse().ok()?, lines.next()?.parse().ok()?);
            return Some(Steam { exe, process, game });
        }
        const KEY: &str = "Software\\Valve\\Steam";
        let number = |key: &str, name: &str| {
            let (mut value, mut size) = (0u32, 4u32);
            (unsafe { RegGetValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut value).cast(), &mut size) } == 0).then_some(value)
        };
        let mut text = [0u16; 512];
        let mut size = size_of_val(&text) as u32;
        let went = unsafe { RegGetValueW(HKEY_CURRENT_USER, wide(KEY).as_ptr(), wide("SteamExe").as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), text.as_mut_ptr().cast(), &mut size) };
        if went != 0 {
            return None;
        }
        let exe = String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]).replace('/', "\\").into();
        // A game it can't tell us about counts as one that's running.
        Some(Steam { exe, process: number(&format!("{KEY}\\ActiveProcess"), "pid").filter(|p| *p != 0)?, game: number(KEY, "RunningAppID").unwrap_or(1) })
    }

    fn look(&self) -> Seen {
        if let Some(folder) = fake::folder() {
            let state = fs::read_to_string(folder.join("steam-state.txt")).ok();
            return self.fixture(state.as_deref().map(str::trim), folder.join("in-a-call.txt").exists());
        }
        if !self.exe.is_absolute() || !self.exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("steam.exe")) {
            return Seen::InUse;
        }
        let Ok(raw) = read::processes() else { return Seen::Busy("the running programs can't be read".into()) };
        let (home, drives) = (lower(self.exe.parent().unwrap_or(Path::new(""))), read::drives());
        let Some(main) = raw.processes.iter().find(|p| p.key.id == self.process && p.key.born > 0) else { return Seen::InUse };
        if read::program(main.key.id, &drives).map(|p| p.to_lowercase()) != Some(lower(&self.exe)) {
            return Seen::InUse; // the number is an old one, and belongs to something else now
        }
        let mut own = vec![];
        for p in family(main, &raw.processes) {
            let Some(path) = read::program(p.key.id, &drives).map(|p| p.to_lowercase()) else { return Seen::Busy("one of its programs can't be read".into()) };
            if !path.starts_with(&format!("{home}\\")) || path.starts_with(&format!("{home}\\steamapps\\")) {
                return Seen::Busy("something it started is still running".into());
            }
            own.push(p);
        }
        let ids: Vec<u32> = own.iter().map(|p| p.key.id).collect();
        if desk_tools::apps::open_now::any_window(&ids) {
            return Seen::InUse;
        }
        if self.game != 0 {
            return Seen::Busy("a game is running".into());
        }
        if let Err(why) = self.downloads() {
            return Seen::Busy(why);
        }
        match desk_mic::listening() {
            Ok(false) if desk_tools::apps::open_now::any_window(&ids) => Seen::InUse,
            Ok(false) => match total_io(own.iter().map(|p| p.io)) {
                Some(io) => Seen::Done(main.key, io),
                None => Seen::Busy("the activity counters overflowed".into()),
            },
            Ok(true) => Seen::Busy("an app is listening to a microphone, so he may be in a call".into()),
            Err(_) => Seen::Busy("Windows can't say whether he's in a call".into()),
        }
    }

    fn fixture(&self, state: Option<&str>, in_call: bool) -> Seen {
        match state {
            Some("open") => Seen::InUse,
            Some("quiet") if self.game != 0 => Seen::Busy("a game is running".into()),
            Some("quiet") if in_call => Seen::Busy("an app is listening to a microphone".into()),
            Some("quiet") => Seen::Done(Key { id: self.process, born: 1 }, 0),
            Some("download") => Seen::Busy("it's downloading or updating something".into()),
            _ => Seen::Busy("its activity can't be confirmed".into()),
        }
    }

    /// Ok when nothing is being downloaded, updated, or removed.
    fn downloads(&self) -> Result<(), String> {
        let home = self.exe.parent().unwrap_or(Path::new(""));
        let read = |file: PathBuf| fs::read(file).map(|b| String::from_utf8_lossy(&b).into_owned());
        let logs = home.join("logs");
        // It moves on to a new file when one is full, so the start can be in the one before.
        let before = read(logs.join("content_log.previous.txt")).unwrap_or_default();
        let now = read(logs.join("content_log.txt")).map_err(|_| "its log of downloads can't be read".to_string())?;
        log_is_quiet(&(before + &now))?;
        let folders = read(home.join("steamapps\\libraryfolders.vdf")).map_err(|_| "its list of games can't be read".to_string())?;
        let mut places: Vec<PathBuf> = values(&folders, "path").map(|p| p.replace("\\\\", "\\").into()).collect();
        if places.is_empty() {
            places.push(home.into());
        }
        let missing = || "its list of games can't be read".to_string();
        for games in places.into_iter().map(|p| p.join("steamapps")) {
            let entries = match fs::read_dir(games) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue, // disconnected drive
                Err(_) => return Err(missing()),
            };
            for file in entries {
                let file = file.map_err(|_| missing())?.path();
                if file.extension().is_some_and(|e| e == "acf") {
                    let text = read(file).map_err(|_| missing())?;
                    // 4 is installed, and 6 is installed with an update that's waiting for its time. Anything else is work.
                    if !matches!(values(&text, "StateFlags").next(), Some("4" | "6")) {
                        return Err("a game is being installed, updated, or removed".into());
                    }
                }
            }
        }
        Ok(())
    }

    /// Steam does the rest itself, and can take its time.
    fn ask(&self) -> Result<(), String> {
        if let Some(folder) = fake::folder() {
            fake::note(&folder, "Steam -shutdown");
            return Ok(());
        }
        Command::new(&self.exe).arg("-shutdown").spawn().map(drop).map_err(|e| e.to_string())
    }
}

fn lower(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// It, and everything it started, and everything those started. Windows gives numbers out again, so a parent has to be older.
fn family<'a>(main: &'a RawProcess, all: &'a [RawProcess]) -> Vec<&'a RawProcess> {
    let mut found = vec![main];
    let mut at = 0;
    while let Some(&parent) = found.get(at) {
        for process in all.iter().filter(|p| p.parent == parent.key.id && p.key.born >= parent.key.born) {
            if !found.iter().any(|p| p.key == process.key) { found.push(process); }
        }
        at += 1;
    }
    found
}

/// Each value with this name in one of Valve's text files: a name and a value in quotes on a line.
fn values<'a>(text: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> {
    text.lines().filter_map(move |l| {
        let mut parts = l.trim().split('"');
        (parts.next() == Some("") && parts.next().is_some_and(|n| n.eq_ignore_ascii_case(name))).then(|| parts.nth(1)).flatten()
    })
}

/// Steam writes a line each time something about a download changes. The last one for each has to say it's over.
fn log_is_quiet(text: &str) -> Result<(), String> {
    const REST: [&str; 3] = ["Fully Installed", "Update Required", "Update Optional"];
    let mut last: BTreeMap<(&str, &str), bool> = BTreeMap::new();
    let mut started = false;
    for line in text.lines().filter_map(|l| l.split_once("] ").map(|l| l.1)) {
        if line.starts_with("Client version:") {
            // Whatever it was doing before that ended when it did.
            (started, last) = (true, BTreeMap::new());
        }
        let Some((app, what)) = line.strip_prefix("AppID ").and_then(|l| l.split_once(' ')) else { continue };
        let Some((kind, to)) = what.split_once(" changed : ") else { continue };
        let over = if kind == "state" {
            let to = to.split(" (").next().unwrap_or(to);
            to.split(',').map(str::trim).filter(|s| !s.is_empty()).all(|s| REST.contains(&s))
        } else {
            to.trim() == "None"
        };
        last.insert((app, kind), over);
    }
    if !started {
        return Err("its log of downloads doesn't say when it started".into());
    }
    if last.values().all(|over| *over) { Ok(()) } else { Err("it's downloading or updating something".into()) }
}

/// Goes with the tray's reading once a minute.
#[derive(Default)]
pub struct Launchers {
    steam: Watch,
}

impl Launchers {
    pub fn minute(&mut self, engine: &Engine) {
        if !engine.settings().is_ok_and(|s| s.steam_leaves) {
            return *self = Launchers::default();
        }
        let steam = Steam::find();
        let seen = steam.as_ref().map_or(Seen::InUse, Steam::look);
        let last = match &seen { Seen::Done(key, io) => Some((*key, *io)), _ => None };
        match (self.steam.next(seen), steam) {
            (Next::Say(what), _) => engine.log().line(&what),
            (Next::Ask, Some(steam)) => {
                // Reading all the manifests takes time. Confirm the same quiet session and permission again.
                let still_idle = Steam::find().is_some_and(|current| {
                    current.exe == steam.exe && current.process == steam.process
                        && matches!(current.look(), Seen::Done(key, io) if last.is_some_and(|old| still_quiet(old, (key, io))))
                });
                if !still_idle || !engine.settings().is_ok_and(|s| s.steam_leaves) {
                    return *self = Launchers::default();
                }
                engine.log().line(&match steam.ask() {
                    Ok(()) => "ok Steam: its window was closed and nothing was going on, so it was asked to exit".into(),
                    Err(e) => format!("FAILED Steam: it couldn't be asked to exit: {e}"),
                });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: Key = Key { id: 7, born: 1 };

    #[test]
    fn final_check_rejects_a_restart_reset_spike_or_overflow() {
        let before = (KEY, 100);
        assert!(still_quiet(before, (KEY, 100 + QUIET - 1)));
        assert!(!still_quiet(before, (KEY, 100 + QUIET)));
        assert!(!still_quiet(before, (KEY, 99)));
        assert!(!still_quiet(before, (Key { born: 2, ..KEY }, 100)));
        assert_eq!(total_io([u64::MAX, 1].into_iter()), None);
    }

    #[test]
    fn stand_in_call_and_game_suspend_the_quiet_checks() {
        let mut s = Steam { exe: PathBuf::new(), process: KEY.id, game: 0 };
        let mut w = Watch::default();
        assert_eq!(w.next(s.fixture(Some("quiet"), false)), Next::Nothing);
        assert!(matches!(w.next(s.fixture(Some("quiet"), true)), Next::Say(_)));
        assert_eq!(w.next(s.fixture(Some("quiet"), false)), Next::Nothing);
        s.game = 123;
        assert!(matches!(w.next(s.fixture(Some("quiet"), false)), Next::Say(_)));
        s.game = 0;
        assert_eq!(w.next(s.fixture(Some("quiet"), false)), Next::Nothing);
        assert_eq!(w.next(s.fixture(Some("quiet"), false)), Next::Ask);
    }

    #[test]
    fn it_asks_after_two_quiet_looks_and_only_once() {
        let mut w = Watch::default();
        assert_eq!(w.next(Seen::Done(KEY, 100)), Next::Nothing, "it may have been closed a second ago");
        assert_eq!(w.next(Seen::Done(KEY, 200)), Next::Ask);
        assert!(matches!(w.next(Seen::Done(KEY, 300)), Next::Say(_)), "it's still there, and that's its own business");
        for _ in 0..5 {
            assert_eq!(w.next(Seen::Done(KEY, 300)), Next::Nothing);
        }
        w.next(Seen::InUse);
        w.next(Seen::Done(KEY, 400));
        assert_eq!(w.next(Seen::Done(KEY, 400)), Next::Ask, "he opened it again and closed it");
    }

    #[test]
    fn anything_in_between_starts_the_minute_again() {
        let mut w = Watch::default();
        for between in [Seen::InUse, Seen::Busy("a game is running".into())] {
            w.next(Seen::Done(KEY, 0));
            w.next(between);
            assert_eq!(w.next(Seen::Done(KEY, 0)), Next::Nothing);
            w.next(Seen::InUse);
        }
        w.next(Seen::Done(KEY, 0));
        assert_eq!(w.next(Seen::Done(KEY, QUIET)), Next::Nothing, "it's reading or writing a lot");
        assert_eq!(w.next(Seen::Done(KEY, 0)), Next::Nothing, "a helper exited and the totals fell");
        assert_eq!(w.next(Seen::Done(Key { id: 7, born: 2 }, QUIET)), Next::Nothing, "it was started again");
    }

    #[test]
    fn why_it_stays_is_only_written_down_once() {
        let mut w = Watch::default();
        assert!(matches!(w.next(Seen::Busy("a game is running".into())), Next::Say(_)));
        assert_eq!(w.next(Seen::Busy("a game is running".into())), Next::Nothing);
        assert!(matches!(w.next(Seen::Busy("something else".into())), Next::Say(_)));
    }

    /// Lines as Steam wrote them on this PC, with the times and sizes changed.
    #[test]
    fn a_download_is_over_when_its_last_line_says_so() {
        let quiet = |lines: &str| log_is_quiet(&lines.lines().map(|l| format!("[2026-12-26 00:37:06] {}\n", l.trim())).collect::<String>());
        assert!(quiet("Client version: 1").is_ok());
        assert!(quiet("").is_err(), "a log it can't make sense of");
        assert!(quiet("AppID 1 state changed : Fully Installed,").is_err(), "it can't tell where this run began");
        let run = "Client version: 1
            AppID 1 state changed : Update Required,Fully Installed,Update Queued,Update Running,Update Started,
            AppID 1 App update changed : Running Update,Downloading,Staging,";
        assert!(quiet(run).is_err());
        let half = format!("{run}\nAppID 1 App update changed : None");
        assert!(quiet(&half).is_err(), "the state still says it's running");
        let over = format!("{half}\nAppID 1 state changed : Fully Installed,");
        assert!(quiet(&over).is_ok());
        assert!(quiet(&format!("{over}\nAppID 2 Workshop update changed : Running Update,")).is_err());
        assert!(quiet(&format!("{over}\nAppID 1 state changed : Update Required,Fully Installed, (Update delayed for 30 secs)")).is_ok());
        assert!(quiet(&format!("{over}\nAppID 1 state changed : Fully Installed,App Running,")).is_err());
        assert!(quiet(&format!("{over}\nAppID 1 state changed : Something New,")).is_err());
        assert!(quiet(&format!("{run}\nClient version: 1")).is_ok(), "Steam was started again since");
    }

    #[test]
    fn valves_files() {
        let text = "\"AppState\"\n{\n\t\"appid\"\t\t\"228980\"\n\t\"StateFlags\"\t\t\"1026\"\n\t\"name\"\t\t\"The StateFlags game\"\n}";
        assert_eq!(values(text, "StateFlags").collect::<Vec<_>>(), ["1026"]);
        assert_eq!(values("\t\"path\"\t\t\"D:\\\\Games\"", "path").next(), Some("D:\\\\Games"));
    }

    fn p(id: u32, parent: u32, born: i64) -> RawProcess {
        RawProcess { key: Key { id, born }, parent, name: String::new(), cpu: 0, memory: 0, io: 0, threads: 1, handles: 1, session: 1 }
    }

    #[test]
    fn everything_it_started_counts_and_nothing_older_does() {
        let all = [p(1, 0, 5), p(2, 1, 6), p(3, 2, 7), p(4, 1, 2), p(5, 9, 8)];
        let ids: Vec<u32> = family(&all[0], &all).iter().map(|p| p.key.id).collect();
        assert_eq!(ids, [1, 2, 3], "4 is older than its parent, so the number was used before");
    }
}
