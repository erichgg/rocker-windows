//! Keeps what's known about the drive up to date, in a folder of Rocker's own beside its settings. The page starts this
//! when it opens and the tray starts it once a week, and either way it's another program (`run`, with --refresh) that
//! ends when it's done.
//!
//! It reads the folders that changed when Windows still has the list of them (`refresh`), and the whole drive whenever
//! that wouldn't be sure to come out the same. It gives way to a full-screen program, and to a PC that's short of
//! memory. One that starts by itself also waits for a laptop to be plugged in. Two never run at once.
//!
//! What's in the folder, for C:. Another drive has its own, with its letter in the name.
//! - `latest-c.rkl`: the latest scan, all of it, in one file (`latest`). The page calls it Now. A new one takes its place
//!   in one step, so the page and the next refresh never see half of one and half of another.
//! - `snapshot-YYYY-MM-DD.txt`: one a week, so there's something to compare with. They're never written over by a later
//!   day. The newest 52 are kept, which is a year. D:'s are `snapshot-d-YYYY-MM-DD.txt`.
//!
//! Nothing here deletes or writes over a file Rocker didn't write, whatever it's called (`saved::ours`).

use std::cell::Cell;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{CloseHandle, HANDLE, RECT, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::Win32::UI::Shell::{QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowRect, IsZoomed};
use windows::core::HSTRING;

use super::big::Biggest;
use super::day::Day;
use super::journal::Mark;
use super::latest::{self, Back, Front};
use super::refresh::{self, After, Ask, Before, Whole, refresh};
use super::saved::{new_id, ours, sum, sweep, write_private};
use super::scan;
use super::tree::Tree;
use super::walk::{Fail, How, Place, Progress, behind, walk_at, windows_own};
use super::{Drive, EVERY, Usage};

/// The folder's name, in the folder Rocker keeps its settings in.
pub const FOLDER: &str = "storage";
/// What the program ends with when something else had to go first. The search's check uses the same number for it.
pub const BUSY: i32 = 75;
/// When the list of changes is lost, a whole scan this recent, in seconds, is still good enough to open the page on.
const RECENT: u64 = 10 * 60;
/// The changes are followed for this many days at most, and then the whole drive is read again to be sure.
const SURE: u64 = 28 * 86_400;
/// Less free memory than this, and it waits. The scan takes under 100 MB of it.
const SPARE: u64 = 1 << 30;
/// How many of the weekly ones are kept: a year of them.
const WEEKS: usize = 52;

pub fn folder(home: &Path) -> PathBuf {
    home.join(FOLDER)
}

fn seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What a scan found, either way it was done.
struct Found {
    tree: Tree,
    big: Biggest,
    several: Vec<u32>,
    skipped: u64,
    unverified: u64,
    /// When the whole drive was last read.
    whole: u64,
}

/// One bringing up to date.
pub struct Job<'a> {
    /// Where it's kept.
    pub folder: &'a Path,
    /// Where it's read, and what that's called on the page. They're the same but in a test.
    pub root: &'a str,
    pub how: How,
    /// Nobody pressed a button for it, so when Windows has lost the list of changes, a scan from a few minutes ago will do.
    pub by_itself: bool,
    /// Whether something else has to go first. It's asked a few times a second.
    pub busy: &'a dyn Fn() -> bool,
    /// Hears how many files have been met, a few times a second.
    pub tell: &'a dyn Fn(u64),
}

#[derive(Debug, PartialEq)]
pub enum Ended {
    /// Only what had changed was read: this many folders.
    Changes(u64),
    /// The whole drive was read, and why, unless it was the first time.
    Whole(Option<Whole>),
    /// What's there is new enough.
    Fresh,
    /// Something else has to go first. Nothing was changed.
    Busy,
    Failed(String),
}

/// A folder of scans that's this program's alone for now. Windows lets go of it however the program ends, and nothing is
/// written in the folder for it. It has to be let go on the thread that took it, and can't be sent to another.
pub struct Held { mutex: HANDLE, _pins: Vec<std::fs::File> }

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: this thread has the mutex, and the handle isn't used after this.
        let _ = unsafe { (ReleaseMutex(self.mutex), CloseHandle(self.mutex)) };
    }
}

/// Waits until no other program is writing in the folder, for 20 minutes at most. The folder has to be there.
pub fn hold(folder: &Path) -> std::io::Result<Held> {
    hold_while(folder, &|| false)
}

fn hold_while(folder: &Path, stop: &dyn Fn() -> bool) -> std::io::Result<Held> {
    let pins = super::saved::pin(folder, false)?;
    let whole = std::fs::canonicalize(folder)?.to_string_lossy().to_lowercase();
    let name = HSTRING::from(format!(r"Global\Rocker storage {:016x}", sum(whole.as_bytes())));
    // SAFETY: the name ends in a zero and lives through the call.
    let one = unsafe { CreateMutexW(None, false, &name) }?;
    let started = Instant::now();
    let why = loop {
        // SAFETY: the mutex remains open until this wait has ended.
        match unsafe { WaitForSingleObject(one, 200) } {
            // One that ended without letting go left nothing half done: every file is swapped in whole.
            WAIT_OBJECT_0 | WAIT_ABANDONED => return Ok(Held { mutex: one, _pins: pins }),
            WAIT_TIMEOUT if stop() => break std::io::Error::from(std::io::ErrorKind::Interrupted),
            WAIT_TIMEOUT if started.elapsed() < Duration::from_secs(20 * 60) => continue,
            WAIT_TIMEOUT => break std::io::Error::other("another scan has been going on for 20 minutes"),
            _ => break std::io::Error::last_os_error(),
        }
    };
    // SAFETY: the handle isn't used after this.
    let _ = unsafe { CloseHandle(one) };
    Err(why)
}

fn managed(home: Option<&Path>, destination: &Path) -> bool {
    home.is_some_and(|home| home.is_absolute() && folder(home) == destination)
}

impl Job<'_> {
    fn called(&self) -> &str {
        self.how.called.as_deref().unwrap_or(self.root)
    }

    pub fn run(&self) -> Ended {
        self.run_for(None)
    }

    /// A caller's --out is never a grant to maintain history. Only the window or tray knows its home.
    pub(super) fn run_for(&self, home: Option<&Path>) -> Ended {
        if (self.busy)() { return Ended::Busy; }
        let private = managed(home, self.folder);
        let _pins = match super::saved::pin(self.folder, true) {
            Ok(pins) => pins,
            Err(e) => return Ended::Failed(format!("The folder for the scans can't be made: {e}.")),
        };
        let was = latest::id(self.folder, self.called());
        let _held = match hold_while(self.folder, self.busy) {
            Ok(held) => held,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => return Ended::Busy,
            Err(e) => return Ended::Failed(format!("The folder for the scans can't be written to: {e}.")),
        };
        // Another one finished while this one waited for it.
        if latest::id(self.folder, self.called()).is_some_and(|now| Some(now) != was) {
            return Ended::Fresh;
        }
        if (self.busy)() {
            return Ended::Busy;
        }
        if private { sweep(self.folder); }
        if self.how.quiet {
            // The reading of what changed is done on this thread. A whole scan's threads each do the same.
            behind(self.how.spare);
        }
        let (asked, began) = (seconds(), Instant::now());
        // The drive that has this letter now. Everything from here on is about that one, whatever happens to the letter.
        let Some(place) = Place::of(self.root, &self.how.known) else { return self.failed(Fail::NotThere) };
        let mut why = None;
        if let Some((front, back)) = latest::load(self.folder, self.called()) {
            let recent = asked.saturating_sub(front.when) < RECENT;
            match self.changes(&place, front, back, asked) {
                Ok((found, read, mark)) => return self.keep(&place, found, Some(mark), began, private, Ended::Changes(read)),
                Err(Whole::Stopped) => return Ended::Busy,
                Err(Whole::Top(fail)) => return self.failed(fail),
                // It's of this drive and not from the future, or that would have been the reason.
                Err(Whole::Lost | Whole::TooMuch) if recent && self.by_itself => return Ended::Fresh,
                Err(reason) => why = Some(reason),
            }
        } else if latest::file_for(self.folder, self.called()).exists() {
            why = Some(Whole::Damaged);
        }
        // Before anything is read, so what changes in the meantime is read next time.
        let mark = refresh::mark(&place);
        let progress = Progress::default();
        let walked = walk_at(&place, self.root, &self.how, &progress, &mut || {
            (self.tell)(progress.files.load(Relaxed));
            if (self.busy)() {
                progress.stop.store(true, Relaxed);
            }
        });
        match walked {
            Ok(w) => {
                let found = Found { tree: w.tree, big: w.big, several: w.several, skipped: w.skipped_reparse, unverified: w.link_unverified as u64, whole: asked };
                self.keep(&place, found, mark, began, private, Ended::Whole(why))
            }
            Err(Fail::Stopped) => Ended::Busy,
            Err(fail) => self.failed(fail),
        }
    }

    fn failed(&self, fail: Fail) -> Ended {
        Ended::Failed(match fail {
            Fail::Unreadable(code) => format!("Windows won't let {} be read (error {code}).", self.called()),
            _ => format!("There's no {}.", self.called()),
        })
    }

    /// Reads only what changed, if that's sure to come out the same as reading everything.
    fn changes(&self, place: &Place, front: Front, back: Back, asked: u64) -> Result<(Found, u64, Mark), Whole> {
        if place.id == 0 || front.drive != place.id {
            return Err(Whole::OtherDrive);
        }
        if front.when > asked || back.whole > asked {
            return Err(Whole::Clock);
        }
        if asked - back.whole > SURE {
            return Err(Whole::Old);
        }
        let Back { tree, whole, mark, skipped, unverified, several } = back;
        let ask = Ask {
            #[cfg(test)]
            fixture: self.how.called.is_some(),
            saved: Some(self.folder),
            ..Ask::new(place, self.called(), &tree).with_big(self.how.big)
        };
        let before = Before { tree, big: front.big, several, mark: mark.ok_or(Whole::Lost)? };
        let last: Cell<Option<Instant>> = Cell::new(None);
        let After { tree, big, several, read, mark } = refresh(&ask, before, &mut || {
            // It's asked for every few hundred folders, which is much more often than the answer can change.
            last.get().is_none_or(|last| last.elapsed() > Duration::from_millis(250)) && {
                last.set(Some(Instant::now()));
                (self.busy)()
            }
        })?;
        Ok((Found { tree, big, several, skipped, unverified, whole }, read, mark))
    }

    fn keep(&self, place: &Place, found: Found, mark: Option<Mark>, began: Instant, private: bool, ended: Ended) -> Ended {
        if (self.busy)() { return Ended::Busy; }
        let took = began.elapsed().as_secs_f64();
        let usage = place.volume.as_ref().and_then(|volume| Usage::read(&HSTRING::from(volume)));
        let own = place.volume.as_deref().map(windows_own).unwrap_or_default();
        if !place.is_still(self.root) {
            return Ended::Failed(format!("{} became another drive during the scan, so it wasn't saved.", self.called()));
        }
        let (day, time) = Day::now();
        let at = format!("{} {time}", day.dashed());
        let Found { tree, mut big, several, skipped, unverified, whole } = found;
        let text = scan::write_with_usage(&tree, took, usage.as_ref().map(Usage::space), &at, usage.as_ref().map(|u| u.used), own, unverified);
        big.when = seconds();
        let front = Front { id: new_id(), when: big.when, drive: place.id, text, big };
        if let Err(e) = latest::save(self.folder, self.called(), &front, &Back { tree, whole, mark, skipped, unverified, several }) {
            return Ended::Failed(format!("The scan finished and couldn't be saved: {e}."));
        }
        // Only now, so a week's copy is always of a scan that was kept.
        match save_week(self.folder, self.called(), day, &front.text, private) {
            Ok(()) => ended,
            Err(e) => Ended::Failed(format!("The scan is saved, and this week's copy to compare with isn't: {e}.")),
        }
    }
}

/// Inspect the newest candidates first. A routine refresh usually needs to parse only one.
fn newest_first(folder: &Path, root: &str, today: Day) -> impl Iterator<Item = Day> + use<> {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let one = |file: std::fs::DirEntry| {
        let day = scan::day_in(file.file_name().to_str()?, root)?;
        let meta = file.metadata().ok()?;
        (day <= today && meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0)
            .then(|| (day, file.path()))
    };
    let mut days: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().filter_map(one).collect();
    days.sort_unstable_by_key(|(day, _)| *day);
    days.into_iter().rev().filter_map(|(day, path)| ours(&path).ok()?.then_some(day))
}

fn weeks(folder: &Path, root: &str, today: Day) -> Vec<Day> {
    let mut days: Vec<_> = newest_first(folder, root, today).collect();
    days.reverse();
    days
}

/// Keeps a copy when the last one is a week old, and lets the oldest go when there are more than a year's.
fn save_week(folder: &Path, root: &str, today: Day, text: &str, private: bool) -> std::io::Result<()> {
    if !newest_first(folder, root, today).next().is_none_or(|last| last.plus(EVERY) <= today) {
        return Ok(());
    }
    write_private(&folder.join(scan::name_for(root, today)), text.as_bytes())?;
    // Only in the folder that's Rocker's own. Anywhere else, somebody chose to keep them.
    if private {
        let days = weeks(folder, root, today);
        for day in &days[..days.len().saturating_sub(WEEKS)] {
            let old = folder.join(scan::name_for(root, *day));
            if std::fs::symlink_metadata(&old)?.is_file() && ours(&old)? { std::fs::remove_file(old)?; }
        }
    }
    Ok(())
}

/// A window that covers its whole screen, and isn't one that's only been maximized or the desktop itself.
fn covers(window: RECT, screen: RECT, maximized: bool, class: &str) -> bool {
    !maximized
        && !matches!(class, "Progman" | "WorkerW" | "Shell_TrayWnd" | "XamlExplorerHostIslandWindow" | "Windows.UI.Core.CoreWindow")
        && window.left <= screen.left && window.top <= screen.top && window.right >= screen.right && window.bottom >= screen.bottom
}

/// Whether a full-screen program is in front: a game, a film, or a presentation.
fn full_screen() -> bool {
    // SAFETY: a plain question with no arguments.
    if unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| [QUNS_RUNNING_D3D_FULL_SCREEN, QUNS_BUSY, QUNS_PRESENTATION_MODE].contains(&s)) {
        return true;
    }
    // Windows doesn't always count a game that's a window without a frame.
    // SAFETY: these only ask about a window. One that's gone answers no, and each answer goes in a value of ours.
    unsafe {
        let front = GetForegroundWindow();
        let (mut window, mut class) = (RECT::default(), [0u16; 64]);
        let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if front.is_invalid() || GetWindowRect(front, &mut window).is_err() || !GetMonitorInfoW(MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST), &mut screen).as_bool() {
            return false;
        }
        let len = GetClassNameW(front, &mut class).max(0) as usize;
        covers(window, screen.rcMonitor, IsZoomed(front).as_bool(), &String::from_utf16_lossy(&class[..len]))
    }
}

/// What has to go first, if anything, in words for the page. A test's stand-in drive waits for nothing but a file that
/// says to.
pub fn something_else_first() -> Option<&'static str> {
    const FULL_SCREEN: &str = "The scan waits while a full-screen program is in front.";
    #[cfg(not(feature = "released"))]
    if let Some(fake) = std::env::var_os("DESK_CONTROL_FAKE") {
        return Path::new(&fake).join("busy").exists().then_some(FULL_SCREEN);
    }
    if super::load::heavy() {
        return Some("The scan waits while other programs are busy.");
    }
    if full_screen() {
        return Some(FULL_SCREEN);
    }
    crate::program::memory().is_some_and(|(all, used)| all.saturating_sub(used) < SPARE).then_some("The scan waits until 1 GB of memory is free.")
}

/// Whether a laptop is running on its battery, in words for the page. Only a scan that starts by itself waits for that.
pub fn on_battery() -> Option<&'static str> {
    #[cfg(not(feature = "released"))]
    if let Some(fake) = std::env::var_os("DESK_CONTROL_FAKE") {
        return Path::new(&fake).join("battery").exists().then_some(BATTERY);
    }
    let mut power = SYSTEM_POWER_STATUS::default();
    // SAFETY: `power` is ours for Windows to fill in.
    (unsafe { GetSystemPowerStatus(&mut power) }.is_ok() && power.ACLineStatus == 0).then_some(BATTERY)
}

const BATTERY: &str = "The scan waits while this PC is on battery.";

/// Why a scan starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Start {
    /// Somebody pressed the button.
    Pressed,
    /// By itself, and the page has nothing to show until it's done.
    First,
    /// By itself, to bring what's there up to date. It's behind everything else, for the drive too.
    Behind,
}

/// How a program that's bringing it up to date is getting on.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// Files met so far.
    Files(u64),
    Done,
    /// It gave way to something else, and to what.
    Later(String),
    Failed(String),
}

/// The program that scans. A test names its own, and gives it a stand-in for the drive.
#[derive(Debug, Clone)]
pub struct Scanner {
    pub program: PathBuf,
    pub fake: Option<PathBuf>,
}

impl Scanner {
    pub fn here() -> Option<Scanner> {
        Some(Scanner { program: std::env::current_exe().ok()?, fake: None })
    }

    fn command(&self, folder: &Path, root: &str, start: Start) -> Command {
        let mut command = Command::new(&self.program);
        command.args(["--scan", root, "--refresh", "--out"]).arg(folder);
        command.args(match start {
            Start::Pressed => &[][..],
            Start::First => &["--by-itself"],
            Start::Behind => &["--by-itself", "--background"],
        });
        #[cfg(not(feature = "released"))]
        if let Some(fake) = &self.fake {
            command.env("DESK_CONTROL_FAKE", fake);
        }
        command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW.0);
        command
    }
}

/// Closing the pipe requests cancellation even if the owning process exits unexpectedly.
pub(super) fn owner_closed() -> Arc<AtomicBool> {
    use std::io::Read;
    let closed = Arc::new(AtomicBool::new(false));
    let gone = closed.clone();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read(&mut [0]);
        gone.store(true, Relaxed);
    });
    closed
}

fn finish_child(child: &mut Child) {
    finish_child_within(child, 850)
}

fn finish_child_within(child: &mut Child, ms: u32) {
    use std::os::windows::io::AsRawHandle;
    drop(child.stdin.take());
    // SAFETY: Child owns this process handle until after the wait. Never wait indefinitely on disk I/O.
    let ended = unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), ms) };
    if ended != WAIT_OBJECT_0 {
        let _ = child.kill();
        // SAFETY: Same process handle as above, still held by this Child.
        let _ = unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), 250) };
    }
    let _ = child.try_wait();
}

/// Keep the child owned even when the page switches drives.
pub struct Updating {
    program: Arc<Mutex<Child>>,
    quiet: Arc<AtomicBool>,
}

impl Updating {
    /// `root` is the drive. `tell` is called on another thread, and never after this is dropped or stopped.
    pub fn begin(scanner: &Scanner, folder: &Path, root: &str, start: Start, mut tell: impl FnMut(News) + Send + 'static) -> std::io::Result<Updating> {
        let mut program = scanner.command(folder, root, start).args(["--owner", "--tell"]).stdout(Stdio::piped()).spawn()?;
        let said = program.stdout.take();
        let (program, quiet) = (Arc::new(Mutex::new(program)), Arc::new(AtomicBool::new(false)));
        let going = Updating { program: program.clone(), quiet: quiet.clone() };
        std::thread::spawn(move || {
            let (mut why, mut first) = (String::new(), String::new());
            for line in said.into_iter().flat_map(|s| BufReader::new(s).lines()).map_while(Result::ok) {
                if quiet.load(Relaxed) {
                    // It has nobody to tell now, and doesn't mind.
                    return;
                }
                match line.split_once(' ') {
                    Some(("files", n)) => n.parse().into_iter().for_each(|n| tell(News::Files(n))),
                    Some(("failed", text)) => why = text.into(),
                    Some(("later", text)) => first = text.into(),
                    _ => {}
                }
            }
            // It has closed its end, so it's over or about to be.
            let code = loop {
                if quiet.load(Relaxed) { return; }
                let mut child = super::walk::lock(&program);
                match child.try_wait() {
                    Ok(Some(status)) => break status.code(),
                    Err(_) => break None,
                    Ok(None) => drop(child),
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            if !quiet.load(Relaxed) {
                tell(match code {
                    Some(super::run::DONE | super::run::UNREAD) => News::Done,
                    Some(BUSY) => News::Later(first),
                    _ if why.is_empty() => News::Failed("The scan stopped before it finished.".into()),
                    _ => News::Failed(why),
                });
            }
        });
        Ok(going)
    }

    /// Ends the program too. What it had read so far is let go, and what was kept before is still there.
    pub fn stop(self) { drop(self); }
}

impl Drop for Updating {
    fn drop(&mut self) {
        self.quiet.store(true, Relaxed);
        finish_child(&mut super::walk::lock(&self.program));
    }
}

/// For `--tell`: a line for each piece of news.
pub fn say(line: &str) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

/// For the tray program: starts a scan of a drive when Rocker's own last one of it is a week old, so there's always a week
/// to compare with. A drive nobody ever looked at has none started for it.
pub struct Weekly {
    folder: PathBuf,
    /// The drive the last one was of.
    last: String,
    next: Instant,
    going: Option<Child>,
}

impl Drop for Weekly {
    fn drop(&mut self) {
        if let Some(child) = self.going.as_mut() { finish_child(child); }
    }
}

impl Weekly {
    pub fn new(home: &Path) -> Weekly {
        Weekly { folder: folder(home), last: String::new(), next: Instant::now() + Duration::from_secs(10 * 60), going: None }
    }

    /// Call it every minute or so. It looks once an hour. The error is for the log: one didn't start, or the last one
    /// ended badly.
    pub fn minute(&mut self) -> std::io::Result<()> {
        if let Some(one) = &mut self.going {
            let Some(ended) = one.try_wait()? else { return Ok(()) };
            self.going = None;
            return ended_well(ended.code());
        }
        if Instant::now() < self.next || crate::only_looking() {
            return Ok(());
        }
        self.next = Instant::now() + Duration::from_secs(60 * 60);
        let Some(root) = turn(due(&self.folder, Drive::here().roots(), Day::today()), &self.last) else { return Ok(()) };
        if on_battery().is_some() || something_else_first().is_some() {
            return Ok(());
        }
        let Some(scanner) = Scanner::here() else { return Ok(()) };
        self.going = Some(scanner.command(&self.folder, &root, Start::Behind).args(["--owner", "--threads", "4"]).spawn()?);
        self.last = root;
        Ok(())
    }
}

/// One that gave way to something else is tried again in an hour, so that's no failure.
fn ended_well(code: Option<i32>) -> std::io::Result<()> {
    match code {
        Some(super::run::DONE | super::run::UNREAD | BUSY) => Ok(()),
        Some(code) => Err(std::io::Error::other(format!("it ended with code {code}, and the Storage page says why when it's opened"))),
        None => Err(std::io::Error::other("it was stopped before it finished")),
    }
}

/// The drives whose last weekly one is a week old.
fn due(folder: &Path, roots: Vec<String>, today: Day) -> Vec<String> {
    roots.into_iter().filter(|root| newest_first(folder, root, today).next().is_some_and(|last| last.plus(EVERY) <= today)).collect()
}

/// Whose turn it is. The next letter after the last one goes first, so a drive that can't be read holds nobody up.
fn turn(due: Vec<String>, last: &str) -> Option<String> {
    due.iter().find(|root| root.as_str() > last).or(due.first()).cloned()
}

#[cfg(test)]
mod tests {
    use super::super::refresh::tests::{date, lock, same, shut, unlisted};
    use super::super::saved::tests::scratch;
    use super::super::walk::walk;
    use super::super::{Kept, open, open_on};
    use super::*;
    use std::fs;

    struct Made {
        root: PathBuf,
        folder: PathBuf,
        drive: PathBuf,
    }

    fn made(name: &str) -> Made {
        let root = scratch(name);
        let made = Made { folder: root.join(FOLDER), drive: root.join("drive"), root };
        fs::create_dir_all(made.drive.join("Films\\old")).unwrap();
        fs::write(made.drive.join("Films\\one.mov"), vec![1; 300_000]).unwrap();
        fs::write(made.drive.join("Films\\old\\two.mov"), vec![1; 200_000]).unwrap();
        made
    }

    impl Drop for Made {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn how() -> How {
        How { called: Some("C:\\".into()), threads: Some(2), big: 100_000, ..How::default() }
    }

    impl Made {
        fn run_with(&self, by_itself: bool, busy: &dyn Fn() -> bool) -> Ended {
            Job { folder: &self.folder, root: self.drive.to_str().unwrap(), how: how(), by_itself, busy, tell: &|_| () }.run_for(Some(&self.root))
        }
        fn run(&self) -> Ended {
            self.run_with(true, &|| false)
        }
        fn page(&self) -> super::super::Page {
            open(&Kept { own: self.folder.clone(), history: PathBuf::new(), drive: Drive::StandIn(self.drive.clone()) }).unwrap()
        }
        fn names(&self) -> Vec<String> {
            self.page().big.unwrap().into_iter().map(|f| f.path).collect()
        }
        fn change(&self, change: impl FnOnce(&mut Front, &mut Back)) {
            let (mut front, mut back) = latest::load(&self.folder, "C:\\").unwrap();
            change(&mut front, &mut back);
            latest::save(&self.folder, "C:\\", &front, &back).unwrap();
        }
        fn file(&self) -> PathBuf {
            latest::file_for(&self.folder, "C:\\")
        }
        /// What's kept is exactly what reading everything finds now.
        fn check(&self, what: &str) {
            let now = walk(self.drive.to_str().unwrap(), &how(), &Progress::default(), &mut || ()).unwrap();
            let (front, back) = latest::load(&self.folder, "C:\\").unwrap();
            same(what, (&back.tree, &front.big.files, &back.several), (&now.tree, &now.big.files, &now.several));
        }
    }

    /// The first refresh needs to identify Windows' folder. Its own temporary file shouldn't
    /// trigger another such check, even if the original deleted file stays open.
    #[test]
    fn a_file_deleted_while_open_keeps_the_update_quick() {
        use super::super::journal::{Drive as Journal, LAST_CHECK};
        let made = made("keep-deleted");
        let path = made.drive.join("Films\\one.mov");
        let held = fs::File::open(&path).unwrap();
        assert_eq!(made.run(), Ended::Whole(None));
        fs::remove_file(path).unwrap();
        LAST_CHECK.set(None);
        let end = made.run_with(false, &|| false);
        assert!(matches!(end, Ended::Changes(_)), "{end:?}");
        made.check("while open");
        let checked = LAST_CHECK.get().expect("the refused parent was checked");
        let place = Place::of(made.drive.to_str().unwrap(), &[]).unwrap();
        let (_, back) = latest::load(&made.folder, "C:\\").unwrap();
        let next = Journal::open(&place.path).unwrap().since(back.mark.unwrap(), 1_000_000).unwrap();
        assert!(!next.files.contains(&u128::from(checked)));
        assert_eq!(made.names(), ["C:\\Films\\old\\two.mov"]);
        assert_eq!(fs::read_dir(&made.folder).unwrap().count(), 2);
        assert_eq!(made.run_with(false, &|| false), Ended::Changes(0));
        drop(held);
    }

    /// Nothing changed on the file, but the name we counted it under is now out of sight.
    #[test]
    fn a_moved_folder_shut_under_an_unlisted_parent_doesnt_lose_the_other_name() {
        for denied in ["(RX)", "(RD)"] {
            hidden_move(denied);
        }
    }

    fn hidden_move(denied: &str) {
        let made = made("keep-hidden-move");
        let at = |name: &str| made.drive.join(name);
        fs::create_dir(at("Attic")).unwrap();
        fs::create_dir(at("Hidden")).unwrap();
        fs::hard_link(at("Films\\one.mov"), at("Attic\\first.mov")).unwrap();
        unlisted(&at("Hidden"));
        let first = made.run();
        fs::rename(at("Attic"), at("Hidden\\Attic")).unwrap();
        lock(&at("Hidden\\Attic"), "/deny", denied);
        let end = made.run_with(false, &|| false);
        let fresh = walk(made.drive.to_str().unwrap(), &how(), &Progress::default(), &mut || ()).unwrap();
        shut(&at("Hidden"), "/remove:d");
        shut(&at("Hidden\\Attic"), "/remove:d");
        assert_eq!(first, Ended::Whole(None));
        let (front, back) = latest::load(&made.folder, "C:\\").unwrap();
        same("moved under a shut folder", (&back.tree, &front.big.files, &back.several), (&fresh.tree, &fresh.big.files, &fresh.several));
        assert!(matches!(end, Ended::Whole(Some(Whole::Unsure | Whole::Access))), "{denied}: {end:?}");
    }

    /// By number, NTFS can refuse both opens even when the walk can list the folder by path.
    #[test]
    fn a_changed_folder_without_read_attributes_still_counts() {
        let made = made("keep-no-attributes");
        let folder = made.drive.join("Films\\old");
        lock(&folder, "/deny", "(RA)");
        let first = made.run();
        fs::write(folder.join("two.mov"), vec![1; 524_288]).unwrap();
        let updated = made.run_with(false, &|| false);
        let fresh = walk(made.drive.to_str().unwrap(), &how(), &Progress::default(), &mut || ()).unwrap();
        shut(&folder, "/remove:d");
        assert_eq!(first, Ended::Whole(None));
        assert_eq!(updated, Ended::Whole(Some(Whole::Unsure)));
        let (front, back) = latest::load(&made.folder, "C:\\").unwrap();
        assert_eq!(fresh.tree.denied, 0);
        same("list by path", (&back.tree, &front.big.files, &back.several), (&fresh.tree, &fresh.big.files, &fresh.several));
    }

    /// NTFS can combine two changes to permissions while one handle stays open. The second
    /// change needn't have a record of its own after our mark, but a write inside still does.
    #[test]
    fn a_changed_folder_shut_with_a_handle_still_open_cannot_keep_its_old_files() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, WRITE_DAC};
        let made = made("keep-shut-held");
        let folder = made.drive.join("Films\\old");
        let held = fs::OpenOptions::new().access_mode(WRITE_DAC.0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(&folder).unwrap();
        shut(&folder, "/grant");
        assert_eq!(made.run(), Ended::Whole(None));
        shut(&folder, "/deny");
        fs::write(folder.join("two.mov"), vec![1; 524_288]).unwrap();
        let updated = made.run_with(false, &|| false);
        let fresh = walk(made.drive.to_str().unwrap(), &how(), &Progress::default(), &mut || ()).unwrap();
        drop(held);
        shut(&folder, "/remove:d");
        assert!(matches!(updated, Ended::Whole(Some(Whole::Unsure | Whole::Access))), "{updated:?}");
        let (front, back) = latest::load(&made.folder, "C:\\").unwrap();
        assert_eq!(fresh.tree.denied, 1);
        same("still open", (&back.tree, &front.big.files, &back.several), (&fresh.tree, &fresh.big.files, &fresh.several));
    }

    #[test]
    fn the_first_reads_everything_and_the_next_only_what_changed() {
        let made = made("keep");
        assert_eq!(made.run(), Ended::Whole(None));
        assert_eq!(made.names(), ["C:\\Films\\one.mov", "C:\\Films\\old\\two.mov"]);
        let page = made.page();
        // One scan, though it's kept both as the latest and as this week's.
        assert_eq!((page.scans.len(), page.damaged.len(), page.latest().unwrap().day), (1, 0, Day::today()));

        fs::write(made.drive.join("Films\\three.mov"), vec![1; 900_000]).unwrap();
        fs::remove_file(made.drive.join("Films\\old\\two.mov")).unwrap();
        assert!(matches!(made.run(), Ended::Changes(2)));
        assert_eq!(made.names(), ["C:\\Films\\three.mov", "C:\\Films\\one.mov"]);
        assert!(matches!(made.run(), Ended::Changes(0)));
        assert_eq!(fs::read_dir(&made.folder).unwrap().count(), 2, "the latest and the week's");
        assert_eq!(made.page().latest().unwrap().unread_folders, Some(vec![]));
    }

    #[test]
    fn it_gives_way_and_leaves_what_was_there() {
        let made = made("keep-busy");
        assert_eq!(made.run_with(true, &|| true), Ended::Busy);
        assert!(!made.folder.exists());
        assert_eq!(made.run(), Ended::Whole(None));
        fs::write(made.drive.join("Films\\new.mov"), vec![1; 900_000]).unwrap();
        // Something comes to the front after it began: while it reads what changed, and while it reads everything.
        for whole in [false, true] {
            if whole {
                made.change(|_, back| back.whole = 0);
            }
            let was = fs::read(made.file()).unwrap();
            let asked = Cell::new(0);
            let soon = || {
                asked.set(asked.get() + 1);
                asked.get() > 2
            };
            assert_eq!(made.run_with(true, &soon), Ended::Busy, "whole: {whole}");
            assert!(fs::read(made.file()).unwrap() == was && asked.get() > 2, "whole: {whole}");
        }
        assert_eq!(made.run(), Ended::Whole(Some(Whole::Old)));
    }

    // Everything Windows can do to a drive that the list of changes doesn't tell the whole story of.
    #[test]
    fn whatever_happened_it_ends_as_a_whole_scan_would() {
        let made = made("keep-same");
        let at = |path: &str| made.drive.join(path);
        // One file with a name in two folders. It's counted in the one that comes first.
        fs::create_dir(at("Attic")).unwrap();
        fs::hard_link(at("Films\\one.mov"), at("Attic\\first.mov")).unwrap();
        assert_eq!(made.run(), Ended::Whole(None));
        made.check("the first");
        assert!(made.names().contains(&"C:\\Attic\\first.mov".into()));

        // Access goes, and comes back. The file mustn't go with it, nor be there twice.
        shut(&at("Attic"), "/deny");
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let ended = made.run();
            made.check("shut");
            assert!(made.names().contains(&"C:\\Films\\one.mov".into()));
            // Moved out of a folder nobody can list, to one that can be.
            fs::rename(at("Attic\\first.mov"), at("Films\\again.mov")).unwrap();
            assert_eq!(made.run(), Ended::Whole(Some(Whole::Unsure)));
            made.check("moved out of sight");
            // Windows gives a file no name in a folder that's shut like that. It does in one that only can't be listed.
            shut(&at("Attic"), "/remove:d");
            unlisted(&at("Attic"));
            fs::hard_link(at("Films\\again.mov"), at("Attic\\first.mov")).unwrap();
            made.run();
            made.check("and back");
            ended
        }));
        shut(&at("Attic"), "/remove:d");
        assert_eq!(ended.unwrap(), Ended::Whole(Some(Whole::Access)));
        assert_eq!(made.run(), Ended::Whole(Some(Whole::Access)));
        made.check("opened");

        // Names given and taken away.
        fs::hard_link(at("Films\\old\\two.mov"), at("Attic\\two.mov")).unwrap();
        assert!(matches!(made.run(), Ended::Changes(_)));
        made.check("another name");
        fs::remove_file(at("Attic\\first.mov")).unwrap();
        fs::remove_file(at("Attic\\two.mov")).unwrap();
        assert!(matches!(made.run(), Ended::Changes(_)));
        made.check("names gone");

        // Dates, on a file and on a folder, with nothing else changed.
        date(&at("Films\\one.mov"), 1_600_000_000).unwrap();
        date(&at("Films\\old"), 1_500_000_000).unwrap();
        assert!(matches!(made.run(), Ended::Changes(_)));
        made.check("dates");

        // A junction to somewhere else, which mustn't be walked into.
        let outside = made.root.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("not here.mov"), vec![1; 900_000]).unwrap();
        assert!(Command::new("cmd").args(["/c", "mklink", "/J"]).args([at("Way out"), outside]).output().unwrap().status.success());
        assert!(matches!(made.run(), Ended::Changes(_)));
        made.check("a junction");
        assert!(!made.names().iter().any(|name| name.contains("not here")));
        fs::remove_dir(at("Way out")).unwrap();
        assert!(matches!(made.run(), Ended::Changes(_)));
        made.check("and gone");

        // A scan that was cut off while it was being written. The one before is still whole, and what's left goes.
        let half = made.folder.join("latest-c.rkl.0123456789abcdef.writing");
        fs::write(&half, &fs::read(made.file()).unwrap()[..100]).unwrap();
        fs::write(at("Films\\four.mov"), vec![1; 400_000]).unwrap();
        assert_eq!(made.page().scans.len(), 1);
        assert!(matches!(made.run(), Ended::Changes(_)) && !half.exists());
        made.check("cut off");

        // The clock was ahead at the last scan, and has been put right since.
        for when in [|f: &mut Front, _: &mut Back| f.when += 90_000, |_: &mut Front, b: &mut Back| b.whole += 90_000] {
            made.change(when);
            assert_eq!(made.run(), Ended::Whole(Some(Whole::Clock)));
            made.check("the clock");
        }

        // Another drive has the letter now, with a list of changes that goes on from the same place.
        fs::rename(&made.drive, made.root.join("the old one")).unwrap();
        fs::create_dir_all(at("Films\\old")).unwrap();
        fs::write(at("Films\\old\\two.mov"), vec![1; 700_000]).unwrap();
        assert_eq!(made.run(), Ended::Whole(Some(Whole::OtherDrive)));
        made.check("another drive");
        assert_eq!(made.names(), ["C:\\Films\\old\\two.mov"]);
    }

    #[test]
    fn a_drive_that_goes_during_the_scan_isnt_saved_as_the_one_that_was_there() {
        let made = made("keep-swapped");
        assert_eq!(made.run(), Ended::Whole(None));
        made.change(|_, back| back.whole = 0);
        let was = fs::read(made.file()).unwrap();
        let once = Cell::new(true);
        let swap = |_| {
            if once.replace(false) {
                fs::rename(&made.drive, made.root.join("the old one")).unwrap();
                fs::create_dir(&made.drive).unwrap();
            }
        };
        let ended = Job { folder: &made.folder, root: made.drive.to_str().unwrap(), how: how(), by_itself: true, busy: &|| false, tell: &swap }.run();
        assert!(matches!(ended, Ended::Failed(_)), "{ended:?}");
        assert!(fs::read(made.file()).unwrap() == was);
    }

    #[test]
    fn a_damaged_one_means_a_whole_scan_and_the_page_still_opens() {
        let made = made("keep-damaged");
        assert_eq!(made.run(), Ended::Whole(None));
        for how in ["cut", "gone", "another's"] {
            let whole = fs::read(made.file()).unwrap();
            match how {
                "cut" => fs::write(made.file(), &whole[..100]).unwrap(),
                "gone" => fs::remove_file(made.file()).unwrap(),
                _ => fs::write(made.file(), "not one of these").unwrap(),
            }
            // The week's own copy is still whole. The biggest files are only ever shown with the scan that found them.
            let page = made.page();
            assert_eq!((page.scans.len(), page.damaged.len(), page.big.is_none()), (1, 0, true), "{how}");
            assert_eq!(made.run(), Ended::Whole((how != "gone").then_some(Whole::Damaged)), "{how}");
            assert_eq!(made.names().len(), 2);
        }
        // The file that wasn't one of Rocker's is still there, under another name.
        // Both the cut-short file and the unrelated one are preserved.
        assert_eq!(fs::metadata(made.folder.join("latest-c (kept 1).rkl")).unwrap().len(), 100);
        assert_eq!(fs::read(made.folder.join("latest-c (kept 2).rkl")).unwrap(), b"not one of these");
    }

    #[test]
    fn a_lost_list_waits_when_the_last_scan_is_recent_and_nobody_asked() {
        let made = made("keep-lost");
        assert_eq!(made.run(), Ended::Whole(None));
        let lost = |_: &mut Front, back: &mut Back| back.mark = back.mark.map(|m| Mark { list: m.list ^ 1, ..m });
        made.change(lost);
        assert_eq!(made.run(), Ended::Fresh);
        // Somebody who pressed the button gets a scan.
        assert_eq!(made.run_with(false, &|| false), Ended::Whole(Some(Whole::Lost)));
        made.change(lost);
        made.change(|front, back| (front.when, back.whole) = (front.when - RECENT - 5, back.whole - RECENT - 5));
        assert_eq!(made.run(), Ended::Whole(Some(Whole::Lost)));
        // And after four weeks of following changes, it makes sure.
        made.change(|_, back| back.whole -= SURE + 5);
        assert_eq!(made.run(), Ended::Whole(Some(Whole::Old)));
        let gone = Job { folder: &made.folder, root: "Q:\\nothing here", how: How::default(), by_itself: true, busy: &|| false, tell: &|_| () }.run();
        assert!(matches!(gone, Ended::Failed(_)), "{gone:?}");
    }

    #[test]
    fn two_never_run_at_once() {
        let made = made("keep-two");
        fs::create_dir_all(&made.folder).unwrap();
        // A file of somebody's with the name the lock once had.
        fs::write(made.folder.join("updating"), "mine").unwrap();
        let held = hold(&made.folder).unwrap();
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            for _ in 0..2 {
                let (tell, made) = (tell.clone(), &made);
                scope.spawn(move || tell.send(made.run()).unwrap());
            }
            assert!(told.recv_timeout(Duration::from_millis(600)).is_err(), "it went ahead");
            drop(held);
            let mut ended = [(); 2].map(|()| told.recv_timeout(Duration::from_secs(20)).unwrap());
            ended.sort_by_key(|e| *e == Ended::Fresh);
            // The second one waited for the first, and what that found is new enough.
            assert_eq!(ended, [Ended::Whole(None), Ended::Fresh]);
        });
        assert_eq!(fs::read(made.folder.join("updating")).unwrap(), b"mine");
    }

    #[test]
    fn two_drives_in_one_folder_keep_to_themselves() {
        let made = made("keep-drives");
        assert_eq!(made.run(), Ended::Whole(None));
        let other = made.root.join("drive-d");
        fs::create_dir_all(other.join("Music")).unwrap();
        fs::write(other.join("Music\\song.flac"), vec![1; 400_000]).unwrap();
        let run = || Job { folder: &made.folder, root: other.to_str().unwrap(), how: How { called: Some("D:\\".into()), ..how() }, by_itself: true, busy: &|| false, tell: &|_| () }.run();
        assert_eq!(run(), Ended::Whole(None), "a scan of C: is none of D:");
        let kept = Kept { own: made.folder.clone(), history: PathBuf::new(), drive: Drive::StandIn(made.drive.clone()) };
        let page = open_on(&kept, "D:\\").unwrap();
        assert_eq!((page.scans.len(), page.drive.clone()), (1, Drive::StandIn(other.clone())));
        assert_eq!(page.big.unwrap().iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["D:\\Music\\song.flac"]);
        // C:'s is as it was, and each has a week's copy of its own.
        assert_eq!(made.names(), ["C:\\Films\\one.mov", "C:\\Films\\old\\two.mov"]);
        assert_eq!(["C:\\", "D:\\"].map(|root| weeks(&made.folder, root, Day::today()).len()), [1, 1]);
    }

    /// The start of a snapshot of Rocker's own.
    const OURS: &str = "== C:\\  (scanned in 1 s, 0 folders unread, smaller folders 0.0 GB, loose files 1.0 GB)\nDONE 02:47\n";

    #[test]
    fn a_week_has_one_snapshot_and_a_year_of_them_is_kept() {
        let root = scratch("keep-week");
        let folder = root.join(FOLDER);
        fs::create_dir(&folder).unwrap();
        let day = |d: &str| Day::read(d).unwrap();
        let (last, count) = (day("2026-12-28"), || fs::read_dir(&folder).unwrap().count());
        let (c, d) = ("C:\\", "D:\\");
        let due = |on: Day| due(&folder, vec![c.into(), d.into()], on);
        assert!(due(last).is_empty(), "nobody has scanned yet");
        fs::write(folder.join("snapshot-2026-12-14.txt"), OURS).unwrap();
        fs::write(folder.join("snapshot-2026-12-21.txt"), OURS).unwrap();
        // One from when the clock was wrong, and one that isn't Rocker's, are neither gone by nor counted.
        fs::write(folder.join("snapshot-2031-01-01.txt"), OURS).unwrap();
        fs::write(folder.join("snapshot-2024-01-01.txt"), "his notes").unwrap();
        assert_eq!(weeks(&folder, c, last), [day("2026-12-14"), day("2026-12-21")]);
        assert!(due(day("2026-12-27")).is_empty() && due(last) == [c]);
        save_week(&folder, c, day("2026-12-27"), OURS, true).unwrap();
        assert_eq!(count(), 4);
        for week in 0..60 {
            save_week(&folder, c, last.plus(week * EVERY), OURS, true).unwrap();
        }
        let kept = weeks(&folder, c, last.plus(59 * EVERY));
        assert_eq!((kept.len(), kept[0], kept[WEEKS - 1]), (WEEKS, last.plus(8 * EVERY), last.plus(59 * EVERY)));
        assert_eq!((count(), fs::read_to_string(folder.join("snapshot-2024-01-01.txt")).unwrap().as_str()), (WEEKS + 2, "his notes"));
        // Another drive's are its own: C:'s being there doesn't stand in for one, and none of C:'s go for them.
        assert!(weeks(&folder, d, last.plus(59 * EVERY)).is_empty());
        let theirs = OURS.replace("C:", "D:");
        for week in 0..60 {
            save_week(&folder, d, last.plus(week * EVERY), &theirs, true).unwrap();
        }
        assert_eq!((weeks(&folder, d, last.plus(59 * EVERY)).len(), weeks(&folder, c, last.plus(59 * EVERY))), (WEEKS, kept));
        assert!(folder.join("snapshot-d-2028-02-07.txt").exists() && count() == 2 * WEEKS + 2);
        // Both are due a week later, and each has its turn.
        let both = due(last.plus(60 * EVERY));
        assert_eq!((both.as_slice(), turn(both.clone(), ""), turn(both.clone(), c), turn(both.clone(), d)), (&[c.to_string(), d.to_string()][..], Some(c.into()), Some(d.into()), Some(c.into())));
        // In a folder somebody else chose, none ever go.
        let other = root.join("disk_scans");
        fs::create_dir(&other).unwrap();
        (0..60).for_each(|week| save_week(&other, c, last.plus(week * EVERY), OURS, false).unwrap());
        assert_eq!(fs::read_dir(&other).unwrap().count(), 60);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn how_a_scan_starts_says_who_its_behind_and_a_bad_end_is_told() {
        let scanner = Scanner { program: "rocker.exe".into(), fake: None };
        let all = |start| scanner.command(Path::new("x"), "D:\\", start).get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let given = |start| all(start).split_off(5);
        assert_eq!(all(Start::Pressed), ["--scan", "D:\\", "--refresh", "--out", "x"]);
        assert_eq!(given(Start::Pressed), Vec::<String>::new());
        assert_eq!(given(Start::First), ["--by-itself"]);
        assert_eq!(given(Start::Behind), ["--by-itself", "--background"]);
        assert!([Some(0), Some(4), Some(BUSY)].into_iter().all(|code| ended_well(code).is_ok()));
        assert!([Some(1), Some(2), None].into_iter().all(|code| ended_well(code).is_err()));
    }

    #[test]
    fn what_covers_the_screen_is_told_from_what_only_fills_it() {
        let screen = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let game = |window, maximized, class| covers(window, screen, maximized, class);
        assert!(game(screen, false, "UnrealWindow"));
        assert!(!game(RECT { bottom: 1392, ..screen }, false, "UnrealWindow"), "the taskbar shows");
        assert!(!game(RECT { left: -8, top: -8, right: 2568, bottom: 1448 }, true, "Notepad"));
        assert!(!game(screen, false, "Progman") && !game(screen, false, "WorkerW"));
    }
}

#[test]
fn review_caller_storage_is_not_ours() {
    let home = super::saved::tests::scratch("review-history");
    let folder = home.join("chosen").join("storage");
    std::fs::create_dir_all(&folder).unwrap();
    let first = Day::read("2020-01-01").unwrap();
    for week in 0..=52 {
        let day = first.plus(7 * week);
        let text = format!("== C:\\  (scanned in 1 s, 0 folders unread, smaller folders 0.0 GB, loose files 1.0 GB)\nDONE {} 02:47:53\n", day.dashed());
        save_week(&folder, super::C, day, &text, managed(Some(&home), &folder)).unwrap();
    }
    let oldest = folder.join(scan::name_for(super::C, first)).exists();
    std::fs::remove_dir_all(home).unwrap();
    assert!(oldest);
}

#[test]
fn scan_child_observes_owner_shutdown() {
    const CHILD: &str = "ROCKER_STORAGE_PIPE_FIXTURE";
    if std::env::var_os(CHILD).is_some() {
        let closed = owner_closed();
        say("ready");
        let start = Instant::now();
        while !closed.load(Relaxed) && start.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(closed.load(Relaxed));
        return;
    }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "disk::keep::scan_child_observes_owner_shutdown", "--nocapture"])
        .env(CHILD, "1").stdin(Stdio::piped()).stdout(Stdio::piped()).creation_flags(CREATE_NO_WINDOW.0).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    assert!(lines.any(|line| line.is_ok_and(|s| s.ends_with("ready"))));
    // Rocker gives it 0.85 s and then ends it. A busy PC can take longer to end a program, and here it has to leave by itself.
    finish_child_within(&mut child, 10_000);
    assert!(child.try_wait().unwrap().unwrap().success(), "the child should have left on its own");
}

#[test]
fn waiting_for_another_writer_is_interruptible() {
    let folder = super::saved::tests::scratch("review-wait");
    let held = hold(&folder).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let start = Instant::now();
            let result = hold_while(&folder, &|| true);
            assert_eq!(result.err().unwrap().kind(), std::io::ErrorKind::Interrupted);
            assert!(start.elapsed() < Duration::from_secs(5));
        });
    });
    drop(held);
    std::fs::remove_dir_all(folder).unwrap();
}
