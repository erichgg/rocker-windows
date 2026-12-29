//! What's installed: how big it is, when it was last opened, and whether it starts itself. One thread does all of it, only
//! while the page is open. It sleeps until Windows says the list changed, or until he does something. What Windows is slow
//! to tell is asked for on another thread, so he never waits for it.

pub mod installed;
mod kept;
pub mod list;
pub mod menu;
pub mod open_now;
pub mod opened;
pub mod reg;
pub mod starts;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Registry::{REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME, RegNotifyChangeKeyValue};
use windows::Win32::System::Threading::{CreateEventW, GetProcessId, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, SetEvent, WaitForMultipleObjects, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR};

use crate::program::{self, Picture};
use crate::Log;
use kept::Slow;
use list::{App, Found, Icon, Page, Remove};
use reg::Pc;

/// Where everything is read from. A test points it at a PC that's made up.
#[derive(Clone)]
pub struct Where {
    pub pc: Pc,
    pub startup: [Option<PathBuf>; 2],
    /// Desk Control's own note of what was open.
    pub notes: PathBuf,
    /// Reads the parts that aren't in the registry. None for a test, which brings its own.
    pub real: bool,
    pub items: Vec<menu::Item>,
    /// Starts an uninstaller. What it gives back is waited for.
    pub launch: Arc<dyn Fn(&Remove) -> Result<Option<Started>, String> + Send + Sync>,
}

impl Where {
    pub fn here(notes: PathBuf) -> Where {
        Where { pc: Pc::real(), startup: starts::folders(), notes, real: true, items: vec![], launch: Arc::new(launch) }
    }
}

/// A program that was started, and is let go of when this is dropped.
pub struct Started(HANDLE);

unsafe impl Send for Started {}

impl Drop for Started {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub enum News {
    // The list includes an older snapshot until the last part from Windows is in.
    Checking(bool),
    Page(Page),
    Pictures(Vec<(String, Picture)>),
    /// Added up from the folder, for an app that never said.
    Sizes(Vec<(String, u64)>),
    /// Its uninstaller opened, or closed again with the app still there.
    Uninstalling(String, bool),
    /// By its name.
    Uninstalled(String),
    Wrong(String),
}

pub enum Ask {
    Starts { id: String, on: bool },
    Uninstall { id: String, name: String, remove: list::Remove },
    /// Look again. For when he comes back to the window, because the Store doesn't say when an app went.
    Again,
}

enum Msg {
    Do(Ask),
    Changed,
    /// What Windows was asked for, and after how many of his own changes.
    Slow(Slow, Vec<String>, usize),
    Ended(String),
    Stop,
}

pub struct Apps {
    tell: Sender<Msg>,
    over: Arc<AtomicBool>,
}

impl Apps {
    /// `news` is called on another thread. The first is the page, then its pictures.
    pub fn start(at: Where, log: Log, picture: usize, news: impl Fn(News) + Send + 'static) -> Apps {
        let (tell, inbox) = channel();
        let sender = tell.clone();
        let over = Arc::new(AtomicBool::new(false));
        let ended = over.clone();
        let news = {
            let over = over.clone();
            Box::new(move |n| if !over.load(Ordering::Relaxed) { news(n) })
        };
        thread::spawn(move || {
            let work = Work { at, log, news, tell: sender, over: ended, slow: Slow::default(), asking: false, asked_again: false, changes: 0, page: Page::default(), picture, drawn: vec![], sizes: HashMap::new(), going: vec![] };
            with_com(|| work.run(inbox))
        });
        Apps { tell, over }
    }

    pub fn asker(&self) -> impl Fn(Ask) + 'static {
        let (tell, looking) = (self.tell.clone(), crate::only_looking());
        move |what| {
            if !looking || matches!(what, Ask::Again) {
                let _ = tell.send(Msg::Do(what));
            }
        }
    }
}

impl Drop for Apps {
    /// Nothing more comes after this. It isn't waited for, so leaving the page never holds up the window.
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        let _ = self.tell.send(Msg::Stop);
    }
}

struct Work {
    at: Where,
    log: Log,
    news: Box<dyn Fn(News)>,
    tell: Sender<Msg>,
    over: Arc<AtomicBool>,
    slow: Slow,
    /// Windows is being asked for the slow part now, and whether it has to be asked again after.
    asking: bool,
    asked_again: bool,
    /// How many times he changed a task. An answer from before a change is out of date.
    changes: usize,
    page: Page,
    picture: usize,
    /// Which have a picture, or never will.
    drawn: Vec<String>,
    sizes: HashMap<String, u64>,
    /// Uninstallers that are open: which app, and its name.
    going: Vec<(String, String)>,
}

impl Work {
    fn run(mut self, inbox: Receiver<Msg>) {
        (self.news)(News::Checking(true));
        // Before the first look, so a change while it looks isn't missed.
        let _watch = Watch::new(&self.at.pc, self.tell.clone());
        match Slow::open(&kept::file(&self.at.notes)).filter(|_| self.at.real) {
            Some(slow) => {
                self.slow = slow;
                self.look(true);
                self.ask_windows();
            }
            None => {
                // The very first time, there's nothing to open on.
                let (slow, wrong) = ask_windows(&self.at, &self.slow);
                self.keep(slow, wrong);
                self.look(true);
            }
        }
        if !self.asking { (self.news)(News::Checking(false)); }
        let mut stop = self.extras(&inbox);
        while !stop {
            let Ok(first) = inbox.recv() else { break };
            let mut again = false;
            if matches!(first, Msg::Changed | Msg::Do(Ask::Again | Ask::Starts { .. }) | Msg::Ended(_)) {
                (self.news)(News::Checking(true));
            }
            stop = self.hear(first, &mut again);
            // An installer writes many lines at once. One look at the end of them is enough.
            while again && !stop {
                match inbox.recv_timeout(Duration::from_millis(250)) {
                    Ok(more) => stop = self.hear(more, &mut again),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => stop = true,
                }
            }
            if again && !stop {
                self.look(false);
                if self.at.real && self.asked_again {
                    self.ask_windows();
                }
                if !self.asking { (self.news)(News::Checking(false)); }
                stop = self.extras(&inbox);
            } else if !self.asking {
                (self.news)(News::Checking(false));
            }
        }
    }

    fn hear(&mut self, msg: Msg, again: &mut bool) -> bool {
        match msg {
            Msg::Stop => return true,
            Msg::Changed | Msg::Do(Ask::Again) => (*again, self.asked_again) = (true, true),
            Msg::Slow(slow, wrong, changes) => {
                self.asking = false;
                if changes == self.changes {
                    *again |= slow != self.slow;
                    self.keep(slow, wrong);
                } else {
                    self.asked_again = true;
                }
                if self.asked_again {
                    self.ask_windows();
                }
            }
            Msg::Do(Ask::Starts { id, on }) => {
                if let Err(why) = self.set_starts(&id, on) {
                    (self.log)("FAILED apps: a switch for starting with Windows didn't change");
                    (self.news)(News::Wrong(why));
                }
                *again = true;
            }
            Msg::Do(Ask::Uninstall { id, name, remove }) => self.uninstall(id, name, remove),
            Msg::Ended(id) => {
                // The installer has closed. Keep tracking it until the new list tells us if it went.
                (self.news)(News::Uninstalling(id.clone(), false));
                self.look(false);
                if let Some(at) = self.going.iter().position(|(i, _)| *i == id) {
                    self.going.remove(at);
                }
            }
        }
        false
    }

    /// Ask Windows for the slow part, on a thread of its own. The answer comes in like any other message.
    fn ask_windows(&mut self) {
        // One at a time. If it's being asked already, it's asked once more after that.
        self.asked_again = self.asking;
        if self.asking {
            return;
        }
        self.asking = true;
        let (at, before, tell, changes) = (self.at.clone(), self.slow.clone(), self.tell.clone(), self.changes);
        thread::spawn(move || {
            let (slow, wrong) = ask_windows(&at, &before);
            let _ = tell.send(Msg::Slow(slow, wrong, changes));
        });
    }

    fn keep(&mut self, slow: Slow, wrong: Vec<String>) {
        wrong.iter().for_each(|why| (self.log)(&format!("FAILED apps: {why}")));
        if slow == self.slow {
            return;
        }
        self.slow = slow;
        if self.at.real
            && let Err(e) = self.slow.save(&kept::file(&self.at.notes))
        {
            (self.log)(&format!("FAILED apps: what was read can't be kept, so the page opens slower: {e}"));
        }
    }

    fn look(&mut self, first: bool) {
        let mut page = list::page(gather(&self.at, &self.slow, &self.log, first));
        for a in &mut page.apps {
            if let (None, Some(bytes)) = (a.bytes, self.sizes.get(&a.id)) {
                (a.bytes, a.counted) = (Some(*bytes), true);
            }
        }
        let gone: Vec<(String, String)> = self.going.iter().filter(|(id, _)| !page.apps.iter().any(|a| a.id == *id)).cloned().collect();
        self.going.retain(|g| !gone.contains(g));
        if first || page != self.page {
            self.page = page.clone();
            (self.news)(News::Page(page));
        }
        gone.into_iter().for_each(|(_, name)| (self.news)(News::Uninstalled(name)));
    }

    /// Pictures, and then the sizes nobody gave. These can wait until the page is up. True when it's time to stop.
    fn extras(&mut self, inbox: &Receiver<Msg>) -> bool {
        let new: Vec<(String, Icon)> = self.page.apps.iter().chain(&self.page.others).filter(|a| !self.drawn.contains(&a.id)).map(|a| (a.id.clone(), a.icon.clone())).collect();
        for some in new.chunks(16) {
            let drawn = some.iter().filter_map(|(id, icon)| Some((id.clone(), draw(icon, self.picture)?))).collect::<Vec<_>>();
            self.drawn.extend(some.iter().map(|(id, _)| id.clone()));
            if !drawn.is_empty() {
                (self.news)(News::Pictures(drawn));
            }
        }
        // Only the Store's: each has a folder that's all its own.
        let unknown: Vec<(String, String)> = self.page.apps.iter().filter(|a| a.bytes.is_none() && a.from_store()).filter_map(|a| Some((a.id.clone(), a.folder.clone()?))).collect();
        let mut sizes = vec![];
        for (id, folder) in unknown {
            match inbox.try_recv() {
                Ok(Msg::Stop) | Err(std::sync::mpsc::TryRecvError::Disconnected) => return true,
                // Anything else is his, so it goes first. What's left is counted on the next look.
                Ok(other) => {
                    let _ = self.tell.send(other);
                    let _ = self.tell.send(Msg::Changed);
                    break;
                }
                Err(_) => {}
            }
            let bytes = size_of_folder(PathBuf::from(folder), &self.over);
            if bytes > 0 && !self.over.load(Ordering::Relaxed) {
                self.sizes.insert(id.clone(), bytes);
                sizes.push((id, bytes));
            }
        }
        if !sizes.is_empty() {
            for a in &mut self.page.apps {
                if let (None, Some(bytes)) = (a.bytes, self.sizes.get(&a.id)) {
                    (a.bytes, a.counted) = (Some(*bytes), true);
                }
            }
            (self.news)(News::Sizes(sizes));
        }
        false
    }

    fn app(&self, id: &str) -> Option<&App> {
        self.page.apps.iter().chain(&self.page.others).find(|a| a.id == id)
    }

    fn set_starts(&mut self, id: &str, on: bool) -> Result<(), String> {
        let app = self.app(id).ok_or("It isn't installed any more.")?;
        if on && app.starts.is_empty() {
            let program = app.program.as_deref().ok_or("It doesn't say which program opens it.")?;
            return starts::add(&self.at.pc, &app.name, program).map(|_| ());
        }
        // Off means nothing of it starts. On needs only one, and his own comes first.
        let mut all: Vec<&starts::Start> = app.starts.iter().filter(|s| s.on != on).collect();
        if on {
            all.sort_by_key(|s| matches!(s.how, starts::How::Everyone(_) | starts::How::FolderForEveryone | starts::How::Task(_)));
            all.truncate(1);
        }
        for s in all.into_iter().cloned().collect::<Vec<_>>() {
            starts::set(&self.at.pc, &s, on)?;
            if let starts::How::Task(_) = s.how {
                self.changes += 1;
                self.slow.tasks.iter_mut().filter(|t| t.how == s.how).for_each(|t| t.on = on);
            }
        }
        Ok(())
    }

    fn uninstall(&mut self, id: String, name: String, remove: list::Remove) {
        // An installer can put another app under the same ID while he's being asked.
        if !self.app(&id).is_some_and(|a| a.name == name && a.remove.as_ref() == Some(&remove)) {
            (self.news)(News::Wrong(format!("{name} changed first, so nothing was uninstalled.")));
            return;
        }
        if self.going.iter().any(|(i, _)| *i == id) {
            return;
        }
        match (self.at.launch)(&remove) {
            Err(why) => {
                (self.log)("FAILED apps: an uninstaller didn't open");
                (self.news)(News::Wrong(why));
            }
            Ok(started) => {
                self.going.push((id.clone(), name));
                (self.news)(News::Uninstalling(id.clone(), true));
                // The Store's page in Settings has no end to wait for.
                if let Some(started) = started {
                    let tell = self.tell.clone();
                    thread::spawn(move || {
                        wait_for_all(started);
                        let _ = tell.send(Msg::Ended(id));
                    });
                }
            }
        }
    }
}

/// Most uninstallers copy themselves somewhere else, start the copy, and end. So it's the copies that are waited for.
fn wait_for_all(first: Started) {
    let mut open = vec![(unsafe { GetProcessId(first.0) }, first)];
    while let Some((id, one)) = open.pop() {
        unsafe { WaitForSingleObject(one.0, INFINITE) };
        for (child, parent) in program::parents() {
            if parent == id
                && child != id
                && let Ok(h) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, child) }
            {
                open.push((child, Started(h)));
            }
        }
    }
}

/// Opens the app's own uninstaller, or its page in Settings. It's the same command Windows' own page runs.
fn launch(what: &Remove) -> Result<Option<Started>, String> {
    let (file, words) = match what {
        Remove::Store(family) => (format!("ms-settings:appsfeatures-app?{family}"), String::new()),
        Remove::Command(command) => split(command),
    };
    let (file, words) = (HSTRING::from(file), HSTRING::from(words));
    let mut how = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(words.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // Windows itself asks for an administrator when the uninstaller needs one.
    unsafe { ShellExecuteExW(&mut how) }.map_err(|_| "Its uninstaller didn't open.".to_string())?;
    Ok((matches!(what, Remove::Command(_)) && !how.hProcess.is_invalid()).then_some(Started(how.hProcess)))
}

/// A command as its program, and the words after it.
fn split(command: &str) -> (String, String) {
    let command = expand(command.trim());
    if let Some((program, words)) = command.strip_prefix('"').and_then(|c| c.split_once('"')) {
        return (program.into(), words.trim().into());
    }
    let low = command.to_lowercase();
    // An address, such as a game shop's own way of removing a game.
    if low.split_once("://").is_some_and(|(kind, _)| kind.chars().all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))) {
        return (command, String::new());
    }
    let end = [".exe", ".cmd", ".bat", ".vbs", ".lnk", ".ps1", ".pyw", ".py"]
        .iter()
        .filter_map(|e| low.match_indices(e).map(|(at, _)| at + e.len()).find(|end| low[*end..].is_empty() || low[*end..].starts_with(' ')))
        .min();
    match end {
        // Letters outside English can be longer in lower case. Then the places don't match, and the whole of it is the program.
        Some(end) if low.len() == command.len() && command.is_char_boundary(end) => (command[..end].into(), command[end..].trim().into()),
        _ => (command, String::new()),
    }
}

/// The program in a command.
pub fn program_in(command: &str) -> Option<String> {
    Some(split(command).0).filter(|p| !p.is_empty())
}

/// What a command opens, in lower case: a program, or a line in the Start menu by its id.
fn opened_by(command: &str) -> Option<String> {
    let (program, words) = split(command);
    (!program.is_empty()).then(|| what_opens(program, &words).to_lowercase())
}

/// An app from the Store is started by handing its id to Explorer, and then it's the app that matters.
fn what_opens(program: String, words: &str) -> String {
    let low = words.to_ascii_lowercase();
    let id = low.find("shell:appsfolder\\").map(|at| words[at + "shell:appsfolder\\".len()..].split('"').next().unwrap_or_default().trim());
    id.filter(|id| !id.is_empty()).map_or(program, str::to_string)
}

/// `%ProgramFiles%\App` with the real folder in it.
pub fn expand(text: &str) -> String {
    if !text.contains('%') {
        return text.into();
    }
    let mut out = vec![0u16; 4096];
    let length = unsafe { ExpandEnvironmentStringsW(&HSTRING::from(text), Some(&mut out)) } as usize;
    if length == 0 || length > out.len() { text.into() } else { String::from_utf16_lossy(&out[..length - 1]) }
}

fn draw(icon: &Icon, size: usize) -> Option<Picture> {
    match icon {
        Icon::Menu(id) => menu::picture(id, size),
        Icon::File(file, n) => program::picture(file, *n, size),
        Icon::None => None,
    }
}

fn size_of_folder(folder: PathBuf, over: &AtomicBool) -> u64 {
    let (mut all, mut todo) = (0, vec![folder]);
    while let Some(folder) = todo.pop().filter(|_| !over.load(Ordering::Relaxed)) {
        for one in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            match one.file_type() {
                Ok(kind) if kind.is_dir() => todo.push(one.path()),
                Ok(kind) if kind.is_file() => all += one.metadata().map_or(0, |m| m.len()),
                _ => {}
            }
        }
    }
    all
}

fn with_com<T>(work: impl FnOnce() -> T) -> T {
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let done = work();
        if com.is_ok() {
            CoUninitialize();
        }
        done
    }
}

/// Read what's quick, each kind on a thread of its own because each spends its time waiting, and put it with the rest.
fn gather(at: &Where, slow: &Slow, log: &Log, first: bool) -> Found {
    let (started, running, noted, entries) = thread::scope(|s| {
        let started = s.spawn(|| with_com(|| starts::read(&at.pc, &at.startup)));
        let running = s.spawn(|| if at.real { open_now::programs() } else { vec![] });
        let noted = s.spawn(|| opened::from_windows(&at.pc));
        let entries = installed::read(&at.pc);
        (started.join().unwrap_or_default(), running.join().unwrap_or_default(), noted.join().unwrap_or(Err("reading it stopped")), entries)
    });
    if let (true, Err(why)) = (first, &noted) {
        log(&format!("FAILED apps: Windows' note of what was opened isn't used: {why}"));
    }
    // A shortcut counts by what it opens, and by its own name too, for one that opens the app through something else.
    let mut noted = noted.unwrap_or_default();
    let links: Vec<_> = noted.iter().filter_map(|(k, day)| Some((slow.links.get(k)?.clone(), *day))).collect();
    noted.extend(links);
    let seen = opened::Notes::open(&at.notes);
    Found {
        entries,
        items: slow.items.clone(),
        packages: slow.packages.clone(),
        running,
        noted,
        seen: seen.all().map(|(p, d)| (p.into(), d)).collect(),
        starts: started.into_iter().chain(slow.tasks.iter().cloned()).collect(),
    }
}

/// Ask Windows for the slow part. A made-up PC brings its own.
fn ask_windows(at: &Where, before: &Slow) -> (Slow, Vec<String>) {
    if !at.real {
        let packages = at.items.iter().filter_map(|i| i.family()).map(|f| (f.to_lowercase(), format!("c:\\program files\\windowsapps\\{}", f.to_lowercase()))).collect();
        return (Slow { items: at.items.clone(), packages, ..Slow::default() }, vec![]);
    }
    let shortcuts: Vec<String> = opened::from_windows(&at.pc).unwrap_or_default().into_iter().map(|(k, _)| k).filter(|k| k.ends_with(".lnk")).collect();
    Slow::read(&shortcuts, before)
}

/// For the tray program: a note of what he has open, so more apps can be dated than Windows' own note covers.
pub struct Noting {
    notes: opened::Notes,
    file: PathBuf,
    ready: bool,
}

impl Noting {
    pub fn new(file: PathBuf) -> Noting {
        Noting { notes: opened::Notes::open(&file), file, ready: false }
    }

    /// Call once a minute, where the history of This PC is kept. The first time also makes sure the page has something to
    /// open on, which can take a second.
    pub fn minute(&mut self) -> std::io::Result<()> {
        if !std::mem::replace(&mut self.ready, true) && Slow::open(&kept::file(&self.file)).is_none() {
            ask_windows(&Where::here(self.file.clone()), &Slow::default()).0.save(&kept::file(&self.file))?;
        }
        self.notes.running(open_now::programs().iter().map(String::as_str))
    }
}

/// Tells when an installer or uninstaller changes the list. It sleeps in Windows until then.
struct Watch {
    stop: HANDLE,
    thread: Option<JoinHandle<()>>,
}

struct Handle(HANDLE);
unsafe impl Send for Handle {}

impl Watch {
    fn new(pc: &Pc, tell: Sender<Msg>) -> Option<Watch> {
        const LIST: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
        const LIST_32: &str = "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
        let stop = unsafe { CreateEventW(None, true, false, None) }.ok()?;
        let (pc, end) = (pc.clone(), Handle(stop));
        let thread = thread::spawn(move || unsafe {
            let end = end;
            let keys: Vec<reg::Key> = [pc.everyone.open(LIST), pc.everyone.open(LIST_32), pc.him.open(LIST)].into_iter().flatten().collect();
            let events: Vec<HANDLE> = keys.iter().filter_map(|_| CreateEventW(None, false, false, None).ok()).collect();
            let listen = |i: usize| RegNotifyChangeKeyValue(keys[i].raw(), true, REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET, Some(events[i]), true);
            for i in 0..events.len() {
                let _ = listen(i);
            }
            let all: Vec<HANDLE> = [end.0].into_iter().chain(events.iter().copied()).collect();
            loop {
                let which = WaitForMultipleObjects(&all, false, INFINITE).0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
                if which == 0 || which > events.len() || tell.send(Msg::Changed).is_err() {
                    break;
                }
                let _ = listen(which - 1);
            }
            events.into_iter().for_each(|e| drop(CloseHandle(e)));
        });
        Some(Watch { stop, thread: Some(thread) })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            let _ = SetEvent(self.stop);
            let _ = self.thread.take().map(|t| t.join());
            let _ = CloseHandle(self.stop);
        }
    }
}

/// The page once, for the self-check and for measuring. Reads only.
pub fn once(at: &Where, log: &Log) -> Page {
    let (slow, wrong) = ask_windows(at, &Slow::default());
    wrong.iter().for_each(|why| log(&format!("FAILED apps: {why}")));
    list::page(gather(at, &slow, log, true))
}

/// Whether each part Windows could take away still works. Reads only.
pub fn check() -> Vec<crate::Line> {
    let pc = Pc::real();
    let some = |n: usize, what: &str| if n > 0 { Ok(format!("{n} {what}")) } else { Err(format!("no {what}, which can't be right")) };
    with_com(|| {
        let menu = menu::read().map_err(|e| e.to_string());
        let (programs, store) = menu.iter().flatten().fold((0, 0), |(p, s), i| (p + i.program.is_some() as usize, s + i.family().is_some() as usize));
        vec![
            ("What's installed", some(installed::read(&pc).len(), "entries")),
            ("The Start menu's list", menu.and_then(|_| some(programs, "programs")).and_then(|p| some(store, "from the Store").map(|s| format!("{p}, {s}")))),
            ("When each was last opened (undocumented)", opened::from_windows(&pc).map_err(String::from).and_then(|n| some(n.len(), "dates"))),
            ("What starts with Windows (its switches are undocumented)", some(starts::read(&pc, &starts::folders()).len(), "entries")),
            ("Scheduled tasks", starts::tasks().map(|t| format!("{} run at sign-in", t.len())).map_err(|e| e.to_string())),
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_split_the_way_windows_does() {
        for (command, program, words) in [
            ("\"C:\\Program Files\\Some App\\unins000.exe\" /LOG", "C:\\Program Files\\Some App\\unins000.exe", "/LOG"),
            ("C:\\Program Files\\Some App\\app.exe -tray", "C:\\Program Files\\Some App\\app.exe", "-tray"),
            ("MsiExec.exe /X{1}", "MsiExec.exe", "/X{1}"),
            ("C:\\a.exe.d\\b.exe --x", "C:\\a.exe.d\\b.exe", "--x"),
            ("com.shop.launcher://uninstall/app.exe?x=1", "com.shop.launcher://uninstall/app.exe?x=1", ""),
        ] {
            assert_eq!(split(command), (program.to_string(), words.to_string()));
        }
        assert_eq!(program_in("  "), None);
        assert_eq!(opened_by("explorer.exe \"shell:AppsFolder\\Songs_abc!Songs\"").as_deref(), Some("songs_abc!songs"));
        assert_eq!(opened_by("\"C:\\A\\a.exe\" -tray").as_deref(), Some("c:\\a\\a.exe"));
    }
}
