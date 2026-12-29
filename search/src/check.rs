//! Does the search still work? For after an update to Windows, T3 Code, or this. It really does the job: it reads his
//! folders into memory, finds files and apps it already knows the place of, and times that. It opens no window, starts
//! nothing, and changes nothing of his. The only thing it writes is one folder of its own in the temporary folder, to
//! see a new file turn up, and it deletes that again.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, REG_VALUE_TYPE, RRF_RT_ANY, RegGetValueW};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::core::{PCWSTR, w};

use crate::apps::{self, App, Com};
use crate::find::{self, Items};
use crate::names::{Names, skipped};
use crate::used::{Used, now};
use crate::watch::{Read, Watch, read_counted};
use crate::pages::PAGES;
use crate::{Config, act, stage, sums, t3, wide};

mod deadline;
pub use deadline::{Progress, timed};

/// The marks it was built to. A busy PC can hold up one try, so each gets three and the quickest counts.
const FIND: Duration = Duration::from_millis(50);
const NOTICE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Verdict {
    Works,
    Broken,
    /// The PC held up the measurement. Ask again later.
    TooBusyToSay,
}

impl Verdict {
    /// Exit code shared by the command-line diagnostics.
    pub fn code(self) -> u8 {
        match self {
            Verdict::Works => 0,
            Verdict::Broken => 1,
            Verdict::TooBusyToSay => 75,
        }
    }
}

/// Memory to spare, below which Windows is moving things to the disk and back, and no time means anything.
const SPARE: u64 = 1 << 30;

/// Look at everything, saying a line for each.
pub fn run(config: &Config, say: impl FnMut(&str)) -> Verdict {
    Progress::new().run(config, say)
}

fn inspect(p: &Progress, config: &Config, mut say: impl FnMut(&str)) -> Verdict {
    p.step("COM");
    let _com = Com::new();
    let (mut broken, mut busy) = (None, None);
    let mut line = |what: &'static str, result: Result<String, String>| {
        let ms = p.elapsed().as_millis();
        let (word, detail) = match result {
            Ok(said) => ("ok", said),
            Err(e) if e.starts_with(SLOW) => {
                if p.held_up() {
                    busy.get_or_insert(what);
                } else {
                    broken.get_or_insert((what, "too slow without clear evidence the PC held it up"));
                    p.failed();
                }
                ("SLOW", e[SLOW.len()..].to_owned())
            }
            Err(e) => {
                broken.get_or_insert((what, "the check found a problem"));
                p.failed();
                ("BROKEN", e)
            }
        };
        say(&format!("{word:<8}{what}: {detail} ({ms} ms)"));
    };
    let step = p.step("Apps");
    let apps = apps::list().map_err(|e| e.message()).and_then(|a| if a.len() < 10 { Err(format!("only {} in the Start menu", a.len())) } else { Ok(a) });
    line(step, apps.as_ref().map(|a| format!("{} in the Start menu", a.len())).map_err(Clone::clone));
    let items = Items { apps: apps.unwrap_or_default(), ..Items::default() };
    let step = p.step(deadline::READING);
    let from = Instant::now();
    let names = read_counted(&config.roots, |worker, event| p.work(worker, event));
    line(step, if config.roots.is_empty() || names.is_empty() { Err("none were read".into()) } else { Ok(format!("{} in {:.1} s", names.len(), from.elapsed().as_secs_f32())) });
    line(p.step("Finding files"), files(config, &names, &items, p));
    line(p.step("Finding apps"), known_apps(&names, &items, p));
    line(p.step("Finding settings"), known_pages(&names, &items, p));
    line(p.step("Sums"), if sums::work_out("12.5% of 840").is_some_and(|s| s.answer == "105") { Ok("right".into()) } else { Err("wrong".into()) });
    line(p.step("Saved list"), saved(config, names.len()));
    p.step("Releasing names");
    drop(names);
    let step = p.step("Noticing changes");
    line(step, noticing(p));
    line(p.step("App pictures"), pictures(&items.apps));
    line(p.step("Open windows"), {
        let open = apps::open_now();
        let known = apps::match_up(&items.apps, &open).len();
        if open.is_empty() || known > 0 { Ok(format!("{} open, {known} apps recognised", open.len())) } else { Err(format!("{} open, and none of them recognised", open.len())) }
    });
    line(p.step("Settings links"), link("ms-settings").map(|_| "opened by Windows".into()));
    line(p.step("Web search"), act::browser().map(|_| act::browser_name().into()).ok_or("Windows says there's no browser".into()));
    line(p.step("T3 projects"), t3_projects(config));
    line(p.step("Window toolkit"), stage::start().map(|_| "starts, with no window".into()));
    p.step("Finishing Search");
    if let Some((what, why)) = broken {
        say(&format!("FAILED  {what}: {why}."));
        Verdict::Broken
    } else if let Some(what) = busy {
        say(&format!("BUSY  {what}: the PC was too busy to time this check. Try again later."));
        Verdict::TooBusyToSay
    } else {
        Verdict::Works
    }
}

const SLOW: &str = "slow:";

fn spare() -> u64 {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    if unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok() { m.ullAvailPhys } else { u64::MAX }
}

/// How much this program has worked so far, on every thread.
fn processor_time() -> Option<Duration> {
    let (mut made, mut end, mut kernel, mut user) = Default::default();
    // SAFETY: All four times are written to local FILETIMEs for this process.
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut made, &mut end, &mut kernel, &mut user) }.ok()?;
    let time = |t: FILETIME| Duration::from_nanos(((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) * 100);
    Some(time(kernel) + time(user))
}

/// The top row, and how long it took.
fn first(typed: &str, names: &Names, items: &Items) -> (Vec<find::Found>, Duration) {
    let nothing = Used::load(PathBuf::new());
    let once = || {
        let from = Instant::now();
        let rows = find::find(typed, names, items, &nothing, Path::new(""), now()).rows;
        (rows, from.elapsed())
    };
    let tries = [once(), once(), once()];
    let least = tries.iter().map(|t| t.1).min().unwrap_or_default();
    let [(rows, _), ..] = tries;
    (rows, least)
}

/// A few files in each of his folders, found on the disk without the list, the oldest way there is: go down until
/// there's one.
fn files(config: &Config, names: &Names, items: &Items, p: &Progress) -> Result<String, String> {
    fn down(folder: &Path, deep: usize, out: &mut Vec<PathBuf>) {
        let Ok(inside) = fs::read_dir(folder) else { return };
        let inside: Vec<_> = inside.flatten().filter(|e| !skipped(&e.file_name().to_string_lossy())).collect();
        out.extend(inside.iter().filter(|e| e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.path()).next());
        if deep > 0 && let Some(next) = inside.iter().find(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
            down(&next.path(), deep - 1, out);
        }
    }
    let mut known = Vec::new();
    config.roots.iter().for_each(|r| down(r, 3, &mut known));
    let (mut found, mut low, mut unread, mut slowest) = (0, 0, 0, Duration::ZERO);
    for path in &known {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let folder = path.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy();
        p.work(0, Read::Started);
        let (rows, took) = first(&format!("{name} {folder}"), names, items);
        let hit = rows.iter().take(10).any(|r| r.path() == Some(path));
        if hit {
            found += 1;
        } else if names.find(path).is_some() {
            low += 1;
        } else {
            unread += 1;
        }
        p.query(hit);
        slowest = slowest.max(took);
    }
    // One may have been made or deleted in the meantime.
    let more = missed(low, unread);
    judge(found, known.len(), known.len().saturating_sub(1).max(1), slowest).map(|s| s + &more).map_err(|s| s + &more)
}

/// Why some weren't found, never which. These lines go in a log, and the names are his.
fn missed(low: usize, unread: usize) -> String {
    let was = |n: usize| if n == 1 { "was" } else { "were" };
    let low = (low > 0).then(|| format!("{low} {} read but ranked too low", was(low)));
    let unread = (unread > 0).then(|| format!("{unread} {} never read", was(unread)));
    let why: Vec<String> = low.into_iter().chain(unread).collect();
    if why.is_empty() { String::new() } else { format!(". {}", why.join(", and ")) }
}

fn judge(found: usize, of: usize, least: usize, slowest: Duration) -> Result<String, String> {
    let said = format!("{found} of {of}, slowest {:.0} ms", slowest.as_secs_f32() * 1000.0);
    match (found >= least, slowest <= FIND) {
        (true, true) => Ok(said),
        (true, false) => Err(format!("{SLOW}{said}")),
        (false, _) => Err(said),
    }
}

/// Every app by its whole name, and it has to be on top. Two apps can share one name.
fn known_apps(names: &Names, items: &Items, p: &Progress) -> Result<String, String> {
    let some: Vec<&App> = items.apps.iter().step_by((items.apps.len() / 12).max(1)).collect();
    let (mut found, mut slowest) = (0, Duration::ZERO);
    for a in &some {
        p.work(0, Read::Started);
        let (rows, took) = first(&a.name, names, items);
        let hit = rows.first().is_some_and(|r| r.name == a.name);
        found += hit as usize;
        p.query(hit);
        slowest = slowest.max(took);
    }
    judge(found, some.len(), some.len().saturating_sub(1).max(1), slowest)
}

fn known_pages(names: &Names, items: &Items, p: &Progress) -> Result<String, String> {
    let (mut found, mut slowest) = (0, Duration::ZERO);
    let wanted = [("bluetooth", "Bluetooth"), ("uninstall", "Installed apps"), ("windows update", "Windows Update"), ("night light", "Night light")];
    for (typed, name) in wanted {
        p.work(0, Read::Started);
        let (rows, took) = first(typed, names, items);
        // A file or an app of his own can have the same name.
        let hit = rows.iter().take(3).any(|r| r.name == name);
        found += hit as usize;
        p.query(hit);
        slowest = slowest.max(took);
    }
    judge(found, wanted.len(), wanted.len(), slowest).map(|s| format!("{s}, {} pages", PAGES.len()))
}

fn saved(config: &Config, now: usize) -> Result<String, String> {
    match Names::load(&config.folder.join("search-names.bin"), &config.roots) {
        // It's caught up on at each start, so it only has to be close.
        Ok(n) if n.len() * 2 > now => Ok(format!("{} names", n.len())),
        Ok(n) => Err(format!("only {} of {now} names", n.len())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("not made yet".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// A folder of its own, watched the way his are.
fn noticing(p: &Progress) -> Result<String, String> {
    let folder = std::env::temp_dir().join(format!("desk-search-check-{}", std::process::id()));
    let inside = folder.join("inside");
    fs::create_dir_all(&inside).map_err(|e| e.to_string())?;
    let watch = Watch::start(std::slice::from_ref(&inside), folder.join("names.bin"), Arc::new(|_: &str| {}));
    p.part("Waiting for the watcher");
    watch.settled();
    p.part("Noticing file changes");
    let has = |name: &str| watch.shared.names().find(&inside.join(name)).is_some();
    let wait = |what: &dyn Fn() -> bool| {
        let from = Instant::now();
        while !what() && from.elapsed() < NOTICE {
            std::thread::sleep(Duration::from_millis(5));
        }
        if what() { Ok(from.elapsed()) } else { Err(()) }
    };
    let steps = || -> Result<Duration, String> {
        let bad = |e: std::io::Error| e.to_string();
        fs::write(inside.join("made"), "").map_err(bad)?;
        let made = wait(&|| has("made")).map_err(|_| "a new file didn't show up")?;
        fs::rename(inside.join("made"), inside.join("renamed")).map_err(bad)?;
        let renamed = wait(&|| has("renamed") && !has("made")).map_err(|_| "a renamed file didn't show up")?;
        fs::remove_file(inside.join("renamed")).map_err(bad)?;
        let gone = wait(&|| !has("renamed")).map_err(|_| "a deleted file didn't go")?;
        Ok(made.max(renamed).max(gone))
    };
    let result = steps();
    p.part("Stopping the watcher");
    drop(watch);
    let _ = fs::remove_dir_all(&folder);
    result.map(|t| format!("made, renamed, and deleted, slowest {} ms", t.as_millis()))
}

fn pictures(apps: &[App]) -> Result<String, String> {
    let some: Vec<_> = apps.iter().take(8).collect();
    let how = windows::Win32::UI::Shell::SIIGBF_ICONONLY;
    let got = some.iter().filter(|a| apps::picture(&format!(r"shell:AppsFolder\{}", a.id), 32, 32, how).is_ok()).count();
    if got * 2 > some.len() { Ok(format!("{got} of {}", some.len())) } else { Err(format!("only {got} of {}", some.len())) }
}

/// Whether something opens links that start like this.
fn link(kind: &str) -> Result<(), String> {
    let key = wide(kind);
    let mut what = REG_VALUE_TYPE::default();
    let found = unsafe { RegGetValueW(HKEY_CLASSES_ROOT, PCWSTR(key.as_ptr()), w!("URL Protocol"), RRF_RT_ANY, Some(&mut what), None, None) };
    if found.is_ok() { Ok(()) } else { Err(format!("nothing opens {kind} links")) }
}

fn t3_projects(config: &Config) -> Result<String, String> {
    let Some(projects) = config.t3.as_deref().and_then(t3::projects) else { return Ok("T3 Code isn't here".into()) };
    let projects = projects?;
    link("t3code")?;
    let linked = projects.iter().filter(|p| !p.link.is_empty()).count();
    if projects.is_empty() || linked > 0 { Ok(format!("{} projects, {linked} with a chat to open", projects.len())) } else { Err("none of them has a chat to open".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missed_file_says_why_and_never_which() {
        let home = std::env::temp_dir().join(format!("desk-search-missed-{}", std::process::id()));
        let put = |path: &str, days: u64| {
            let path = home.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let file = fs::File::create(&path).unwrap();
            file.set_modified(std::time::SystemTime::now() - Duration::from_secs(days * 86_400)).unwrap();
        };
        // The first one it comes to is old, and a dozen new ones in folders with the same name are ahead of it.
        put(r"one\box\quokka.txt", 400);
        (0..12).for_each(|i| put(&format!(r"one\more {i}\box\quokka.txt"), 0));
        put(r"two\shelf\wombat.txt", 0);
        let roots = vec![home.join("one"), home.join("two")];
        let config = Config { folder: home.clone(), home: home.clone(), roots, t3: None };
        let names = crate::watch::read_now(&config.roots);
        let (Ok(said) | Err(said)) = files(&config, &names, &Items::default(), &Progress::new());
        let said = said.trim_start_matches(SLOW);
        assert!(said.starts_with("1 of 2, slowest ") && said.ends_with(". 1 was read but ranked too low"), "{said}");
        put(r"two\a new shelf\wombat.txt", 0);
        let said = files(&config, &names, &Items::default(), &Progress::new()).unwrap_err();
        assert!(said.starts_with("0 of 2, slowest ") && said.ends_with(". 1 was read but ranked too low, and 1 was never read"), "{said}");
        for secret in ["quokka", "wombat", "box", "shelf"] { assert!(!said.contains(secret), "{said}"); }
        assert_eq!(missed(0, 0), "");
        fs::remove_dir_all(home).unwrap();
    }
}
