//! Everything behind the window: the list of names, apps, his own things, what's remembered, and what Enter does.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, RwLockReadGuard};

use crate::act::{self, Deed, Doer};
use crate::apps::{self, App, Com, Picture};
use crate::find::{self, Does, Found, Items, Results};
use crate::used::{self, Used};
use crate::watch::Watch;
use crate::{Config, Host, t3};

/// What to do with the chosen row.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum How {
    Enter,
    Admin,
    ShowInFolder,
    CopyPath,
}

pub struct Core {
    pub config: Config,
    pub host: Arc<dyn Host>,
    pub doer: Arc<dyn Doer>,
    pub watch: Watch,
    items: RwLock<Items>,
    used: Mutex<Used>,
    icons: Mutex<HashMap<(String, u32), Arc<Picture>>>,
    pages: std::sync::atomic::AtomicUsize,
    checking_open: Arc<AtomicBool>,
    catalogues: std::sync::atomic::AtomicUsize,
    history_reads: std::sync::atomic::AtomicUsize,
    /// T3's list couldn't be read, which is only worth saying once.
    t3_told: AtomicBool,
}

// The retry runs on the apps worker. It can unwind during either the callback or the read.
struct HistoryRead<'a>(&'a Core);

impl Drop for HistoryRead<'_> {
    fn drop(&mut self) {
        self.0.history_reads.fetch_sub(1, Relaxed);
        self.0.watch.shared.tell();
    }
}

fn apps_file(folder: &Path) -> PathBuf {
    folder.join("search-apps.json")
}

impl Core {
    pub fn new(config: Config, host: Arc<dyn Host>, doer: Arc<dyn Doer>) -> Arc<Core> {
        let log = {
            let host = host.clone();
            Arc::new(move |line: &str| host.log(&format!("search: {line}")))
        };
        let items = Items { apps: apps::load(&apps_file(&config.folder)), things: host.things(), browser: doer.browser_name(), ..Items::default() };
        let names = doer.clone();
        let core = Arc::new(Core {
            watch: Watch::start_after(&config.roots, config.folder.join("search-names.bin"), log, move || names.before_names()),
            used: Mutex::new(Used::load(config.folder.join(crate::used::FILE))),
            items: RwLock::new(items),
            icons: Mutex::default(),
            pages: Default::default(),
            checking_open: Default::default(),
            catalogues: Default::default(),
            history_reads: Default::default(),
            t3_told: AtomicBool::new(false),
            config,
            host,
            doer,
        });
        core.used_news();
        core.refresh(|| {});
        core
    }

    pub(crate) fn items(&self) -> RwLockReadGuard<'_, Items> {
        self.items.read().unwrap_or_else(|e| e.into_inner())
    }

    fn change(&self, how: impl FnOnce(&mut Items)) {
        how(&mut self.items.write().unwrap_or_else(|e| e.into_inner()));
    }

    fn used(&self) -> MutexGuard<'_, Used> {
        self.used.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn used_news(&self) {
        let news = self.used().news();
        news.iter().for_each(|line| self.log(line));
    }

    /// Something else can hold the history for a moment, most likely while Windows starts. Try a few more times, on this
    /// worker, and let go of it between tries so a window never waits. After that, opening Search does the same again, and
    /// each Enter tries once. Typing doesn't, because it's on the window's own thread.
    fn wait_for_history(&self) {
        for pause in [0, 50, 150, 400, 1000] {
            if !self.used().is_unread() { return; }
            std::thread::sleep(std::time::Duration::from_millis(pause));
            let projects = self.items().projects.clone();
            let mut used = self.used();
            if let Err(e) = used.read_again().and_then(|()| used.project_ids(&projects)) {
                drop(used);
                self.log(&format!("FAILED to save what was opened: {e}"));
            }
        }
    }

    fn log(&self, line: &str) {
        self.host.log(&format!("search: {line}"));
    }

    pub fn find(&self, typed: &str) -> Results {
        let names = self.watch.shared.names();
        find::find(typed, &names, &self.items(), &self.used(), &self.config.home, used::now())
    }

    pub fn all_apps(&self) -> Results {
        crate::start::all(&self.items())
    }

    pub fn recent(&self) -> Results {
        let names = self.watch.shared.names();
        find::recent(&names, &self.items(), &self.used(), &self.config.home)
    }

    pub fn window_count(&self, key: &str) -> u32 {
        key.strip_prefix("app:").and_then(|id| self.items().open_counts.get(id).copied()).unwrap_or(0)
    }

    pub(crate) fn app_path(&self, key: &str) -> Option<PathBuf> {
        let id = key.strip_prefix("app:")?;
        let items = self.items();
        let path = Path::new(&items.apps.iter().find(|a| a.id == id)?.exe);
        (path.is_absolute() && path.file_name().is_some()).then(|| path.to_owned())
    }

    pub fn last_used(&self, path: &Path) -> u64 {
        self.used().last(&find::key(path))
    }

    pub fn open_recent(&self, path: PathBuf) -> Result<(), String> {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let row = Found {
            key: find::key(&path), name, kind: find::Kind::File,
            does: Does::Deed(Deed::File(path)), near: String::new(), place: String::new(),
            verb: "Open".into(), icon: find::Icon::Basic(rocker_theme::Basic::File), when: 0, memory: false,
        };
        self.act(&row, How::Enter)
    }

    pub fn web(&self, typed: &str) -> Found {
        find::web(typed, &self.items())
    }

    /// The names of his folders, for saying where it looked.
    pub fn looked_in(&self) -> String {
        let names: Vec<String> = self.config.roots.iter().filter_map(|r| Some(r.file_name()?.to_string_lossy().into_owned())).collect();
        match &names[..] {
            [] => "no folders".into(),
            [one] => one.clone(),
            [a, b] => format!("{a} and {b}"),
            [most @ .., last] => format!("{}, and {last}", most.join(", ")),
        }
    }

    /// Which windows are open now. Quick enough to do before the window shows.
    pub fn look_at_windows(&self) {
        // Asking can wait on a window that's stuck, so the list of apps isn't held meanwhile.
        let apps = self.items().apps.clone();
        let windows = self.doer.open_windows(&apps);
        self.change(|i| {
            i.titles = windows.titles;
            i.open = windows.apps.iter().map(|(id, (hwnd, _))| (id.clone(), *hwnd)).collect();
            i.open_counts = windows.apps.into_iter().map(|(id, (_, count))| (id, count)).collect();
        });
    }

    /// Bring the apps, his things, and T3's projects up to date, away from the window. `then` is called at the end.
    pub fn refresh(self: &Arc<Core>, then: impl FnOnce() + Send + 'static) {
        self.catalogues.fetch_add(1, Relaxed);
        let core = self.clone();
        let work = move || {
            let _com = Com::new();
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| core.refresh_now())).is_err() {
                core.log("FAILED to finish checking apps");
            }
            let retry = core.used().is_unread().then(|| {
                core.history_reads.fetch_add(1, Relaxed);
                HistoryRead(&core)
            });
            core.catalogues.fetch_sub(1, Relaxed);
            then();
            if let Some(_reading) = retry { core.wait_for_history(); }
            core.used_news();
        };
        if let Err(e) = std::thread::Builder::new().name("search-apps".into()).spawn(work) {
            self.catalogues.fetch_sub(1, Relaxed);
            self.watch.shared.tell();
            self.log(&format!("FAILED to look for apps: {e}"));
        }
    }

    pub(crate) fn catalogue_pending(&self) -> bool { self.catalogues.load(Relaxed) != 0 }
    pub(crate) fn retrying_history(&self) -> bool { self.history_reads.load(Relaxed) != 0 }
    pub(crate) fn history_unread(&self) -> bool { self.used().is_unread() }

    pub fn refresh_now(&self) {
        match self.doer.apps() {
            // An empty Start menu means Windows wasn't ready, not that he has no apps.
            Ok(apps) if !apps.is_empty() => {
                if apps != self.items().apps {
                    if let Err(e) = apps::save(&apps_file(&self.config.folder), &apps) {
                        self.log(&format!("FAILED to save the list of apps: {e}"));
                    }
                    self.change(|i| i.apps = apps);
                }
            }
            Ok(_) => self.log("FAILED to look for apps: Windows gave an empty list"),
            Err(e) => self.log(&format!("FAILED to look for apps: {e}")),
        }
        self.look_at_windows();
        let things = self.host.things();
        let projects = self.config.t3.as_deref().and_then(t3::projects);
        let projects = match projects {
            Some(Ok(p)) => {
                self.t3_told.store(false, Relaxed);
                let changed = self.used().project_ids(&p);
                if let Err(e) = changed {
                    self.log(&format!("FAILED to update project history: {e}"));
                }
                p
            }
            Some(Err(e)) => {
                if !self.t3_told.swap(true, Relaxed) {
                    self.log(&format!("FAILED to read T3's projects: {e}"));
                }
                Vec::new()
            }
            None => Vec::new(),
        };
        self.change(|i| {
            i.t3 = i.apps.iter().find(|a| a.name.starts_with("T3 Code")).map(|a| a.id.clone());
            // Without the app there's nothing to open them with.
            i.projects = if i.t3.is_some() { projects } else { Vec::new() };
            i.things = things;
        });
    }

    /// An app's picture at this size, if it's been asked for before.
    pub fn icon(&self, app: &str, px: u32) -> Option<Arc<Picture>> {
        self.icons.lock().unwrap_or_else(|e| e.into_inner()).get(&(app.to_owned(), px)).cloned()
    }

    /// Get an app's picture from Windows. Slow, so never from the window's own thread. Needs COM.
    pub fn fetch_icon(&self, app: &str, px: u32) -> Option<Arc<Picture>> {
        let picture = Arc::new(self.doer.icon(app, px)?);
        self.icons.lock().unwrap_or_else(|e| e.into_inner()).insert((app.to_owned(), px), picture.clone());
        Some(picture)
    }

    /// Do it. What went wrong comes back in words for him, and it's in the log.
    pub fn act(&self, row: &Found, how: How) -> Result<(), String> {
        self.pick("", row, how)
    }

    pub fn pick(&self, typed: &str, row: &Found, how: How) -> Result<(), String> {
        self.pick_and_tell(typed, row, how, &|_| {})
    }

    /// The same, and `switches` hears which it is before it's done: true for switching to an app, and false for opening it. The
    /// row can't say, because the app may have opened or closed since it was drawn.
    pub fn pick_and_tell(&self, typed: &str, row: &Found, how: How, switches: &dyn Fn(bool)) -> Result<(), String> {
        let result = self.try_to(row, how, switches);
        match &result {
            Ok(()) if !row.key.is_empty() && how != How::CopyPath => {
                if let Err(e) = self.used().picked(typed, &row.key, used::now()) {
                    self.log(&format!("FAILED to remember what was opened: {e}"));
                }
                self.used_news();
            }
            Err(e) if !e.is_empty() => self.log(&format!("FAILED {e}")),
            _ => {}
        }
        result
    }

    /// The page may still say Open for an app that just started. Check on
    /// demand from the action worker. A stuck window must neither delay Open
    /// indefinitely nor leave a new thread behind on each subsequent press.
    fn just_opened(&self, id: &str) -> Option<isize> {
        struct Checking(Arc<AtomicBool>);
        impl Drop for Checking {
            fn drop(&mut self) { self.0.store(false, Relaxed); }
        }
        if self.checking_open.swap(true, Relaxed) { return None; }
        let guard = Checking(self.checking_open.clone());
        let doer = self.doer.clone();
        // Matching one executable requires the complete list of apps that share it.
        let apps = self.items().apps.clone();
        let app = id.to_owned();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::Builder::new().name("search check open".into()).spawn(move || {
            let _com = Com::new();
            let found = doer.open_windows(&apps).apps.get(&app).copied()
                .filter(|(window, _)| doer.still_open(*window));
            drop(guard);
            let _ = send.send(found);
        }).ok()?;
        // Only the caller can switch or change the page. A late answer is inert.
        let (window, count) = receive.recv_timeout(std::time::Duration::from_millis(100)).ok()??;
        self.change(|items| {
            items.open.insert(id.to_owned(), window);
            items.open_counts.insert(id.to_owned(), count);
        });
        Some(window)
    }

    fn try_to(&self, row: &Found, how: How, switches: &dyn Fn(bool)) -> Result<(), String> {
        // These rows repeat what he typed. Keep it out of the error log.
        let name = match row.kind {
            find::Kind::Web => "The web search".into(),
            find::Kind::Direct => "That address or path".into(),
            _ => short(&row.name),
        };
        if how == How::Admin {
            let target = match &row.does {
                Does::Switch(_, id) | Does::Deed(Deed::App(id)) if row.kind == find::Kind::App => {
                    if !self.items().apps.iter().any(|a| a.id == *id) {
                        return Err("This app is no longer listed.".into());
                    }
                    act::app_target(id)
                }
                Does::Deed(Deed::File(path)) if executable(path) => path.to_string_lossy().into_owned(),
                _ => return Err("Choose an app or an executable file.".into()),
            };
            return self.doer.run(&Deed::Admin(target)).map_err(|e| {
                if e.is_empty() { e } else { format!("{name} didn't run as administrator: {e}.") }
            });
        }
        if let Some(path) = row.path() {
            if let How::CopyPath = how {
                let path = path.to_string_lossy().into_owned();
                return self.doer.run(&Deed::Copy(path)).map_err(|e| format!("The path wasn't copied: {e}."));
            }
            if row.kind != find::Kind::Direct && let Err(e) = path.symlink_metadata() {
                return Err(self.missing(row, path, &name, &e));
            }
            let deed = if how == How::ShowInFolder { Deed::ShowInFolder(path.into()) } else { Deed::File(path.into()) };
            return self.doer.run(&deed).map_err(|e| format!("{name} didn't open: {e}."));
        }
        if how == How::Enter && row.kind == find::Kind::App
            && let Does::Deed(Deed::App(id)) = &row.does
            && let Some(window) = self.just_opened(id)
        {
            switches(true);
            return self.doer.run(&Deed::SwitchTo(window)).map_err(|e| format!("Couldn't switch to {name}: {e}."));
        }
        match &row.does {
            Does::Deed(Deed::SwitchTo(window)) => {
                if !self.doer.still_open(*window) {
                    self.change(|items| items.titles.retain(|(id, _)| id != window));
                    return Err("That window has closed.".into());
                }
                self.doer.run(&Deed::SwitchTo(*window)).map_err(|e| format!("Couldn't switch to that window: {e}."))
            }
            Does::Switch(window, _) if self.doer.still_open(*window) => {
                switches(true);
                self.doer.run(&Deed::SwitchTo(*window)).map_err(|e| format!("Couldn't switch to {name}: {e}."))
            }
            Does::Switch(_, app) | Does::Deed(Deed::App(app)) => {
                switches(false);
                if let Does::Switch(old, _) = &row.does {
                    self.change(|items| {
                        if items.open.get(app) == Some(old) {
                            items.open.remove(app);
                            items.open_counts.remove(app);
                        }
                    });
                }
                self.doer.run(&Deed::App(app.clone())).map_err(|e| {
                    // It may have been removed since the list was made.
                    if self.doer.apps().is_ok_and(|now| !now.is_empty() && !now.iter().any(|a| a.id == *app)) {
                        self.change(|i| i.apps.retain(|a| a.id != *app));
                        self.used().forget(&row.key);
                        format!("{name} isn't installed any more, so it's off the list.")
                    } else {
                        format!("{name} didn't open: {e}.")
                    }
                })
            }
            Does::Thing(id) => self.host.run(id).map_err(|e| format!("{name} didn't work: {}.", e.trim_end_matches('.'))),
            Does::Power(_) => Err("Choose this action in the Power menu.".into()),
            Does::Forget => self.used().clear().map_err(|e| format!("Couldn’t clear search history. {}.", e.to_string().trim_end_matches('.'))),
            Does::Deed(deed) => self.doer.run(deed).map_err(|e| format!("{name} didn't work: {e}.")),
        }
    }

    /// Why a file on the list can't be reached.
    fn missing(&self, row: &Found, path: &Path, name: &str, why: &std::io::Error) -> String {
        let drive = path.ancestors().last().filter(|d| !d.as_os_str().is_empty());
        if let Some(d) = drive.filter(|d| !d.exists()) {
            self.watch.try_again();
            return format!("{name} is on {}, which isn't connected.", d.display());
        }
        if why.kind() == std::io::ErrorKind::PermissionDenied {
            return format!("Windows won't let you open {name}.");
        }
        // Some programs save a file by deleting it and writing it again, so give it a moment to come back. The list has to
        // agree with the words below too, before it's drawn again. This is an action's own thread.
        let began = std::time::Instant::now();
        let listed = || self.watch.shared.names().find(path).is_some();
        let mut back = false;
        self.watch.look_at(path.into());
        while began.elapsed() < std::time::Duration::from_millis(300) {
            let now = path.symlink_metadata().is_ok();
            if now != back {
                back = now;
                self.watch.look_at(path.into());
            }
            if back == listed() && (back || began.elapsed() >= SAVING) { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if back { return format!("{name} wasn't there just then. Try again."); }
        if listed() { return format!("{name} isn't there any more."); }
        self.used().forget(&row.key);
        format!("{name} isn't there any more, so it's off the list.")
    }

    /// Forget everything he's opened.
    pub fn forget(&self) -> std::io::Result<()> {
        self.used().clear()
    }

    pub(crate) fn page_images(self: &Arc<Self>) -> PageImages {
        self.pages.fetch_add(1, Relaxed);
        PageImages(self.clone())
    }

    fn release_images(&self) {
        let mut icons = self.icons.lock().unwrap_or_else(|e| e.into_inner());
        if self.pages.load(Relaxed) == 0 && !self.watch.shared.busy.load(Relaxed) {
            *icons = HashMap::new();
        }
    }

    /// The main page and a shortcut can be open at the same time. Only the
    /// popup holds up index maintenance. Either may still need the icons.
    pub fn closed(&self) {
        self.watch.shared.busy.store(false, Relaxed);
        self.release_images();
        self.watch.closed();
    }
}

pub(crate) struct PageImages(Arc<Core>);

impl Drop for PageImages {
    fn drop(&mut self) {
        if self.0.pages.fetch_sub(1, Relaxed) == 1 { self.0.release_images(); }
    }
}

pub(crate) fn executable(path: &Path) -> bool {
    path.is_absolute() && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
}

/// How long a file can be missing while a program saves it.
const SAVING: std::time::Duration = std::time::Duration::from_millis(100);

/// Short enough to say in a sentence.
pub(crate) fn short(name: &str) -> String {
    if name.chars().count() <= 48 {
        return name.into();
    }
    let start: String = name.chars().take(30).collect();
    let end: Vec<char> = name.chars().rev().take(14).collect();
    format!("{start}…{}", end.into_iter().rev().collect::<String>())
}

/// Windows itself, for the parts a test replaces.
impl Doer for act::Real {
    fn browser_name(&self) -> &'static str { act::browser_name() }
    fn uses_foreground(&self) -> bool { true }

    fn run(&self, deed: &Deed) -> Result<(), String> {
        act::run(deed)
    }

    fn still_open(&self, window: isize) -> bool {
        act::still_open(window)
    }

    fn apps(&self) -> Result<Vec<App>, String> {
        apps::list().map_err(|e| e.message())
    }

    fn open_now(&self, apps: &[App]) -> HashMap<String, isize> {
        apps::match_up(apps, &apps::open_now())
    }

    fn open_windows(&self, apps: &[App]) -> act::Windows {
        apps::window_list(apps, apps::open_now())
    }

    fn recent_files(&self, app: &str) -> Result<Vec<PathBuf>, ()> { apps::recent_files(app) }

    fn icon(&self, app: &str, px: u32) -> Option<Picture> {
        if let Some(extension) = app.strip_prefix("type:") { return apps::type_picture(extension); }
        let how = windows::Win32::UI::Shell::SIIGBF_ICONONLY;
        apps::picture(&format!(r"shell:AppsFolder\{app}"), px as i32, px as i32, how).ok()
    }

    fn power(&self, action: crate::start::Power) -> Result<(), String> {
        act::power(action)
    }
}
