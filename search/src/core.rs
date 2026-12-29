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
    /// T3's list couldn't be read, which is only worth saying once.
    t3_told: AtomicBool,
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
        let core = Arc::new(Core {
            watch: Watch::start(&config.roots, config.folder.join("search-names.bin"), log),
            used: Mutex::new(Used::load(config.folder.join(crate::used::FILE))),
            items: RwLock::new(items),
            icons: Mutex::default(),
            pages: Default::default(),
            t3_told: AtomicBool::new(false),
            config,
            host,
            doer,
        });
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
        let core = self.clone();
        let work = move || {
            let _com = Com::new();
            core.refresh_now();
            then();
        };
        if let Err(e) = std::thread::Builder::new().name("search-apps".into()).spawn(work) {
            self.log(&format!("FAILED to look for apps: {e}"));
        }
    }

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
        let result = self.try_to(row, how);
        match &result {
            Ok(()) if !row.key.is_empty() && how != How::CopyPath => {
                if let Err(e) = self.used().picked(typed, &row.key, used::now()) {
                    self.log(&format!("FAILED to remember what was opened: {e}"));
                }
            }
            Err(e) if !e.is_empty() => self.log(&format!("FAILED {e}")),
            _ => {}
        }
        result
    }

    fn try_to(&self, row: &Found, how: How) -> Result<(), String> {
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
        match &row.does {
            Does::Deed(Deed::SwitchTo(window)) => {
                if !self.doer.still_open(*window) {
                    self.change(|items| items.titles.retain(|(id, _)| id != window));
                    return Err("That window has closed.".into());
                }
                self.doer.run(&Deed::SwitchTo(*window)).map_err(|e| format!("Couldn't switch to that window: {e}."))
            }
            Does::Switch(window, _) if self.doer.still_open(*window) => {
                self.doer.run(&Deed::SwitchTo(*window)).map_err(|e| format!("Couldn't switch to {name}: {e}."))
            }
            Does::Switch(_, app) | Does::Deed(Deed::App(app)) => self.doer.run(&Deed::App(app.clone())).map_err(|e| {
                // It may have been removed since the list was made.
                if self.doer.apps().is_ok_and(|now| !now.is_empty() && !now.iter().any(|a| a.id == *app)) {
                    self.change(|i| i.apps.retain(|a| a.id != *app));
                    self.used().forget(&row.key);
                    format!("{name} isn't installed any more, so it's off the list.")
                } else {
                    format!("{name} didn't open: {e}.")
                }
            }),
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
        self.watch.look_at(path.into());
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

/// Short enough to say in a sentence.
fn short(name: &str) -> String {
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

    fn recent_files(&self, app: &str) -> Vec<PathBuf> { apps::recent_files(app) }

    fn icon(&self, app: &str, px: u32) -> Option<Picture> {
        if let Some(extension) = app.strip_prefix("type:") { return apps::type_picture(extension); }
        let how = windows::Win32::UI::Shell::SIIGBF_ICONONLY;
        apps::picture(&format!(r"shell:AppsFolder\{app}"), px as i32, px as i32, how).ok()
    }

    fn power(&self, action: crate::start::Power) -> Result<(), String> {
        act::power(action)
    }
}
