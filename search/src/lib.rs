//! The Alt+Space search. It finds apps, files, Windows' settings, and Desk Control's own things by name, and works
//! out sums. It keeps names only, on this PC, and has no network code: a web search hands the words to his browser,
//! and only on Enter.
//!
//! Desk Control's tray starts one [`Search`] and calls [`Search::open`] on the shortcut. Between searches its two
//! threads are asleep.

pub mod act;
pub mod apps;
pub mod check;
pub mod core;
pub mod explorer;
pub mod find;
pub mod icons;
pub mod names;
pub mod page;
pub mod pages;
pub mod peek;
pub mod preview;
pub mod score;
pub mod stage;
pub mod sums;
pub mod t3;
pub mod used;
pub mod watch;
pub mod window;

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::*;
use windows::core::GUID;

use crate::act::Doer;
use crate::core::Core;

/// One of Desk Control's own things, such as a look.
#[derive(Clone, Debug, PartialEq)]
pub struct Thing {
    /// Given back to [`Host::run`]. It's remembered, so it should stay the same between runs.
    pub id: String,
    pub name: String,
    /// "Desk Control" or "This PC".
    pub near: String,
    /// What Enter does: "Put on", "Show", "Turn off".
    pub verb: String,
    /// Everyday words that also find it.
    pub words: String,
    /// One of the names in `icons.rs`.
    pub icon: String,
    /// The look's own colour.
    pub colour: Option<[u8; 3]>,
    /// Shows [`Host::memory`] beside the list.
    pub memory: bool,
}

/// What's using memory, biggest first.
#[derive(Clone, Debug, Default)]
pub struct Memory {
    /// Each app, and how many MB it has.
    pub apps: Vec<(String, u32)>,
    /// "20.8 of 31.7 GB"
    pub in_use: String,
}

/// What the search asks of the program it's in. Called from more than one thread, and never from the tray's own.
pub trait Host: Send + Sync {
    /// One line in Desk Control's log.
    fn log(&self, line: &str);
    fn things(&self) -> Vec<Thing>;
    /// Do one of them. What went wrong comes back in words for him.
    fn run(&self, id: &str) -> Result<(), String>;
    fn memory(&self) -> Option<Memory>;
    fn start_visibility(&self, _shown: bool) {}
}

pub mod start;

#[derive(Clone, Debug)]
pub struct Config {
    /// The application data folder used for the search index and history.
    pub folder: PathBuf,
    /// The folders it finds files in.
    pub roots: Vec<PathBuf>,
    /// The user profile folder used for displaying relative paths.
    pub home: PathBuf,
    /// T3 Code's data folder, when there is one.
    pub t3: Option<PathBuf>,
}

impl Config {
    /// Search configured local roots first, then the Windows known folders.
    pub fn standard(folder: &Path) -> Config {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
        let extra = env!("ROCKER_HOME_ROOTS").split(';').filter(|name| !name.is_empty()).map(|name| home.join(name));
        let windows = [FOLDERID_Downloads, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Pictures, FOLDERID_Videos, FOLDERID_Music];
        let roots = each_once(extra.chain(windows.iter().filter_map(known)));
        let t3 = (env!("ROCKER_LOCAL_PROJECTS") == "true").then(|| home.join(r".t3\userdata"));
        Config { folder: folder.into(), roots, t3, home }
    }
}

/// Resolve a Windows known folder, including redirection.
fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = text.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(text.0 as *const c_void));
        path
    }
}

/// The folders that are there, without one that's inside another or has another inside it, so no file is listed twice. The
/// first one named wins.
fn each_once(folders: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut kept: Vec<(PathBuf, PathBuf)> = vec![];
    for f in folders.filter(|f| f.is_dir()) {
        // The real place, because a folder can be a link to another, or be written in other letters.
        let Ok(real) = f.canonicalize() else { continue };
        if !kept.iter().any(|(_, k)| real.starts_with(k) || k.starts_with(&real)) {
            kept.push((f, real));
        }
    }
    kept.into_iter().map(|(f, _)| f).collect()
}

/// The search, running. Dropping it saves the list of names and ends its threads.
pub struct Search {
    core: Arc<Core>,
}

impl Search {
    /// Returns at once. The saved list is ready within a moment, and everything is read again behind it.
    pub fn start(config: Config, host: Arc<dyn Host>) -> Search {
        let search = Search::start_with(config, host, Arc::new(act::Real));
        Search::warm_up();
        search
    }

    /// Start the windows' thread now, so the first shortcut doesn't wait for it. If it fails, that's said and logged
    /// when the window is opened.
    pub fn warm_up() {
        let _ = std::thread::Builder::new().name("search-warm-up".into()).spawn(stage::start);
    }

    /// The same, with a stand-in for Windows.
    pub fn start_with(config: Config, host: Arc<dyn Host>, doer: Arc<dyn Doer>) -> Search {
        Search { core: Core::new(config, host, doer) }
    }

    /// The shortcut was pressed: open the window, or close it when it's open. Call it as soon as the shortcut comes,
    /// because Windows only lets a program take the keyboard right after one.
    pub fn open(&self) {
        window::toggle(&self.core);
    }

    /// Something was plugged in or out.
    pub fn devices_changed(&self) {
        self.core.watch.try_again();
    }

    /// Forget what he's opened.
    pub fn forget(&self) -> std::io::Result<()> {
        self.core.forget()
    }

    /// Close the window and save.
    pub fn stop(&self) {
        window::close_and_wait();
        self.core.watch.end();
    }

    /// For tests and measuring.
    pub fn core(&self) -> &Arc<Core> {
        &self.core
    }
}

pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_looked_in_once_and_only_if_its_there() {
        let home = std::env::temp_dir().join(format!("desk-search-roots-{}", std::process::id()));
        for f in ["Projects", "Notes", r"OneDrive\Desktop", "Videos"] {
            std::fs::create_dir_all(home.join(f)).unwrap();
        }
        std::fs::write(home.join("Music"), "a file, not a folder").unwrap();
        let wanted = ["Projects", "Notes", "OneDrive", r"OneDrive\Desktop", "Pictures", "Videos", "VIDEOS", "Music", "", "Notes"];
        let got = each_once(wanted.iter().map(|f| home.join(f)));
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(got, ["Projects", "Notes", "OneDrive", "Videos"].map(|f| home.join(f)));
    }

    #[test]
    fn windows_says_where_his_folders_are() {
        let all = [FOLDERID_Downloads, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Pictures, FOLDERID_Videos, FOLDERID_Music];
        assert!(all.iter().filter_map(known).filter(|f| f.is_absolute()).count() > 0);
    }
}
