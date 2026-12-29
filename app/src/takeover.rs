//! Ctrl+Shift+Esc opening This PC instead of Windows' Task Manager. It's off until he turns it on in Setup.
//!
//! Windows lets a value in the registry name a program to run in place of another ("Image File Execution Options",
//! "Debugger"). Ours names a small starter, which asks the tray for This PC and opens Windows' own Task Manager if nothing
//! has shown after two seconds. The value needs an administrator, so turning this on or off is one Windows prompt.
//!
//! If that value ever named a file that isn't there, neither Task Manager would open. So the starter has a place of its
//! own that no update touches, it's put there before the value is written, and it's only removed after the value has been
//! read back as gone. The place is under Program Files because Windows can run it with an administrator's rights, and
//! nothing without those rights should be able to swap it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, GetLastError, HWND, LPARAM};
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows_sys::Win32::System::Diagnostics::Debug::{DebugActiveProcessStop, DebugSetProcessKillOnExit};
use windows_sys::Win32::System::Environment::GetCommandLineW;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::BOOL;

use crate::error::{Error, Result};
use crate::fake;
use crate::place;
use crate::pc::read::wide;

const KEYS: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options";
const VALUE: &str = "Debugger";
pub const STARTER: &str = "Rocker Starter.exe";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Off,
    On,
    /// Another program has taken Task Manager's place, and it's not ours to undo.
    Other(String),
}

/// What's being replaced, and by what. A test uses a made-up program of its own. `folder` is where the starter is.
pub struct Takeover {
    pub program: String,
    pub folder: PathBuf,
}

impl Default for Takeover {
    /// Decision (26 Dec 2026): the starter is the one beside this program, which the installer put in Program Files. It
    /// used to be copied there from his own folder by a copy of the program running as administrator, and any program of
    /// his could have swapped either one first.
    fn default() -> Takeover {
        let beside = std::env::current_exe().ok().and_then(|me| me.parent().map(Path::to_path_buf)).unwrap_or_default();
        Takeover { program: "taskmgr.exe".into(), folder: beside }
    }
}

impl Takeover {
    fn key(&self) -> String {
        format!("{KEYS}\\{}", self.program)
    }

    fn starter(&self) -> PathBuf {
        self.folder.join(STARTER)
    }

    fn line(&self) -> String {
        format!("\"{}\"", self.starter().display())
    }

    pub fn state(&self) -> Result<State> {
        if let Some(folder) = fake::folder() {
            return Ok(if folder.join("takeover.txt").exists() { State::On } else { State::Off });
        }
        let mut text = [0u16; 1024];
        let mut size = size_of_val(&text) as u32;
        let code = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, wide(&self.key()).as_ptr(), wide(VALUE).as_ptr(), RRF_RT_REG_SZ, null_mut(), text.as_mut_ptr() as *mut _, &mut size)
        };
        match code {
            0 => {
                let text = String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]);
                Ok(if text.eq_ignore_ascii_case(&self.line()) { State::On } else { State::Other(text) })
            }
            ERROR_FILE_NOT_FOUND => Ok(State::Off),
            code => Err(Error::Windows { what: "reading what opens Task Manager", code }),
        }
    }

    /// The starter is in its place, and so is the app it opens.
    pub fn ready(&self) -> bool {
        self.starter().is_file() && self.folder.join(place::PROGRAM).is_file()
    }

    /// Have the starter run and end once, before he presses anything. Windows' virus scanner looks through a program the
    /// first time it runs, which took a third of a second, and then not again.
    pub fn warm_up(&self) {
        use std::os::windows::process::CommandExt;
        if fake::folder().is_none() && matches!(self.state(), Ok(State::On)) {
            let _ = Command::new(self.starter()).arg("--check").creation_flags(CREATE_NO_WINDOW).status();
        }
    }

    /// Needs an administrator. Nothing is copied: the starter is the installed one, and only Windows' setting changes.
    pub fn turn_on(&self) -> Result<()> {
        if let State::Other(text) = self.state()? {
            return Err(Error::Refused(format!("another program already opens in place of Task Manager: {text}")));
        }
        // It has to run before anything depends on it. A virus scanner could have other ideas.
        let ran = Command::new(self.starter()).arg("--check").status().map_err(|e| Error::NotFound(format!("{} doesn't start: {e}", self.starter().display())))?;
        if !ran.success() {
            return Err(Error::Refused("the starter doesn't run, so nothing was changed".into()));
        }
        let line = wide(&self.line());
        let code = unsafe { RegSetKeyValueW(HKEY_LOCAL_MACHINE, wide(&self.key()).as_ptr(), wide(VALUE).as_ptr(), REG_SZ, line.as_ptr() as *const _, (line.len() * 2) as u32) };
        if code != 0 {
            return Err(Error::Windows { what: "taking Task Manager's place", code });
        }
        match self.state()? {
            State::On => Ok(()),
            _ => {
                let _ = self.turn_off();
                Err(Error::Refused("Windows didn't keep the change, so it was undone".into()))
            }
        }
    }

    /// Needs an administrator. The value goes and is read back. The starter stays, because it's part of the install.
    pub fn turn_off(&self) -> Result<()> {
        match self.state()? {
            State::Off => {}
            State::Other(text) => return Err(Error::Refused(format!("another program opens in place of Task Manager, not this one: {text}"))),
            State::On => {
                let code = unsafe { RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, wide(&self.key()).as_ptr(), wide(VALUE).as_ptr()) };
                if code != 0 && code != ERROR_FILE_NOT_FOUND {
                    return Err(Error::Windows { what: "giving Task Manager its place back", code });
                }
                if self.state()? != State::Off {
                    return Err(Error::Refused("Windows put the change back".into()));
                }
                self.drop_empty_key();
            }
        }
        Ok(())
    }

    /// Windows has settings of its own under some of these, so only one with nothing in it goes.
    fn drop_empty_key(&self) {
        unsafe {
            let mut key = null_mut();
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide(&self.key()).as_ptr(), 0, KEY_READ, &mut key) != 0 {
                return;
            }
            let (mut keys, mut values) = (1, 1);
            RegQueryInfoKeyW(key, null_mut(), null_mut(), null_mut(), &mut keys, null_mut(), null_mut(), &mut values, null_mut(), null_mut(), null_mut(), null_mut());
            RegCloseKey(key);
            if keys == 0 && values == 0 {
                RegDeleteKeyW(HKEY_LOCAL_MACHINE, wide(&self.key()).as_ptr());
            }
        }
    }
}

// ---- Windows' own ----

// ---- the starter ----

/// How long the starter waits for our window before it opens Windows' own.
const PATIENCE: Duration = Duration::from_secs(2);

/// All the starter does. `line` is how Windows started it: the starter itself, then the program Windows was going to
/// start, then that program's words. What it gives back is what the starter ends with.
pub fn starter(line: &str) -> i32 {
    let handed = after_first(line);
    // Asked before anything is switched over to it.
    if handed == "--check" {
        return 0;
    }
    let since = Instant::now();
    if ask_tray() || start_app() {
        while since.elapsed() < PATIENCE {
            if showing() {
                return 0;
            }
            sleep(Duration::from_millis(15));
        }
    }
    never_mind();
    // Decision (26 Dec 2026): the program Windows handed over is never run from here. Only Windows' own Task Manager is,
    // with the words that came after it.
    open_windows_own(after_first(handed)).is_err() as i32
}

/// The tray isn't running, so start the app that's beside the starter. An administrator's copy of the starter never does:
/// the app goes by his settings, which any program of his can write.
fn start_app() -> bool {
    let beside = std::env::current_exe().ok().and_then(|me| Some(me.parent()?.join(place::PROGRAM)));
    let Some(app) = beside.filter(|app| app.is_file()) else { return false };
    !is_admin() && Command::new(app).args(["--window", "pc"]).spawn().is_ok()
}

pub fn is_admin() -> bool {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return true;
        }
        let (mut is, mut size) = (TOKEN_ELEVATION { TokenIsElevated: 1 }, 0);
        GetTokenInformation(token, TokenElevation, &mut is as *mut _ as *mut _, size_of::<TOKEN_ELEVATION>() as u32, &mut size);
        CloseHandle(token);
        is.TokenIsElevated != 0
    }
}

/// How this program was started, exactly as Windows has it.
pub fn command_line() -> String {
    unsafe {
        let line = GetCommandLineW();
        let length = (0..).take_while(|i| *line.add(*i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(line, length))
    }
}

/// Everything after the first program on the line, exactly as Windows gave it.
fn after_first(line: &str) -> &str {
    let rest = match line.strip_prefix('"') {
        Some(l) => l.split_once('"').map_or("", |(_, r)| r),
        None => line.split_once(' ').map_or("", |(_, r)| r),
    };
    rest.trim()
}

/// Where Windows' own Task Manager is. Decision (26 Dec 2026): the folder is asked from Windows, and never read from
/// SystemRoot or any other variable, which whoever started this program could have set.
pub fn windows_own() -> Result<PathBuf> {
    let mut folder = [0u16; 300];
    let length = unsafe { GetSystemDirectoryW(folder.as_mut_ptr(), folder.len() as u32) } as usize;
    if length == 0 || length >= folder.len() {
        return Err(Error::Windows { what: "asking where Windows is", code: unsafe { GetLastError() } });
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&folder[..length])).join("Taskmgr.exe"))
}

/// Open Windows' own Task Manager, whatever Ctrl+Shift+Esc does. `words` go after it, such as the tab it was asked for.
/// Decision (26 Dec 2026): it's the only program this ever starts. The starter used to run whatever line it was handed.
pub fn open_windows_own(words: &str) -> Result<()> {
    let own = match stand_in() {
        Some(test) => test,
        None => {
            if let Some(folder) = fake::folder() {
                fake::note(&folder, "pc open Windows' Task Manager");
                return Ok(());
            }
            windows_own()?
        }
    };
    start_past(&format!("\"{}\" {words}", own.display()))
}

/// In tests/takeover.rs, a program of the test's own stands in for Windows' Task Manager, so the real one is never started.
#[cfg(not(feature = "released"))]
fn stand_in() -> Option<PathBuf> {
    fake::folder().and(std::env::var_os("DESK_CONTROL_STAND_IN")).map(PathBuf::from)
}

#[cfg(feature = "released")]
fn stand_in() -> Option<PathBuf> {
    None
}

/// Start a command line without the registry value above getting in the way. Only for Windows' own Task Manager, and a test. Windows doesn't look at it for a program that's
/// started to be debugged, or a debugger could never start anything. So this starts it that way and lets go at once.
pub fn start_past(line: &str) -> Result<()> {
    let mut line = wide(line);
    unsafe {
        let start = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut process = PROCESS_INFORMATION::default();
        if CreateProcessW(null(), line.as_mut_ptr(), null(), null(), 0, DEBUG_ONLY_THIS_PROCESS | DEBUG_PROCESS, null(), null(), &start, &mut process) == 0 {
            return Err(Error::Windows { what: "opening Windows' Task Manager", code: GetLastError() });
        }
        AllowSetForegroundWindow(process.dwProcessId);
        // Letting go ends the debugging, not the program, but only when Windows has been told so first.
        DebugSetProcessKillOnExit(0);
        let let_go = DebugActiveProcessStop(process.dwProcessId) != 0;
        let code = GetLastError();
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
        if let_go { Ok(()) } else { Err(Error::Windows { what: "letting go of Windows' Task Manager", code }) }
    }
}

// ---- finding our own window, for the starter and for a second start ----

/// A name for something there's only one of. A test never finds the real one's, and tests that run side by side each have
/// their own, from DESK_CONTROL_TEST. One that sets no name has its folder's number instead.
pub fn name(what: &str) -> Vec<u16> {
    let whose = match (fake::folder(), std::env::var("DESK_CONTROL_TEST")) {
        (None, _) => "main".into(),
        (Some(_), Ok(test)) => format!("test{test}"),
        (Some(folder), Err(_)) => format!("test-{:x}", crate::session::of_folder(&folder)),
    };
    wide(&format!("desk-control-{whose}-{what}"))
}

unsafe extern "system" fn find(window: HWND, found: LPARAM) -> BOOL {
    // One that's closing is still there for a moment, but nobody can see it.
    if unsafe { GetPropW(window, name("window").as_ptr()).is_null() || IsWindowVisible(window) == 0 } {
        return 1;
    }
    unsafe { *(found as *mut HWND) = window };
    0
}

/// The window that's open, if there is one.
pub fn open_window() -> Option<HWND> {
    let mut found: HWND = null_mut();
    unsafe { EnumWindows(Some(find), &mut found as *mut HWND as LPARAM) };
    (!found.is_null()).then_some(found)
}

/// Observe the current desktop without posting a message or changing focus.
pub fn visible_state() -> (bool, bool) {
    // SAFETY: the class name is NUL-terminated, and no window name is required.
    let tray = unsafe { FindWindowW(name("tray").as_ptr(), null()) };
    (!tray.is_null(), open_window().is_some())
}

/// On screen, and answering. One that's stuck is no use to him.
pub fn showing() -> bool {
    open_window().is_some_and(|w| unsafe {
        let mut answer = 0;
        IsIconic(w) == 0 && SendMessageTimeoutW(w, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 200, &mut answer) != 0
    })
}

/// The message that asks for one of the window's tabs. The tray opens the window for it when there isn't one.
pub fn show_tab() -> u32 {
    static NUMBER: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *NUMBER.get_or_init(|| unsafe { RegisterWindowMessageW(name("tab").as_ptr()) })
}

/// Ask the tray for This PC, and let it bring the window to the front. False when the tray isn't running.
pub fn ask_tray() -> bool {
    unsafe {
        let tray = FindWindowW(name("tray").as_ptr(), null());
        if tray.is_null() {
            return false;
        }
        let mut owner = 0;
        GetWindowThreadProcessId(tray, &mut owner);
        AllowSetForegroundWindow(owner);
        PostMessageW(tray, show_tab(), 1, 0) != 0
    }
}

/// In place of a page: he has Windows' own now, so a window that's still waiting to open doesn't come up over it.
pub const NO_LONGER: i32 = -1;

fn never_mind() {
    // SAFETY: the name ends in zero, and only numbers are sent. A tray that isn't there only makes the message fail.
    unsafe {
        let tray = FindWindowW(name("tray").as_ptr(), null());
        if !tray.is_null() {
            PostMessageW(tray, show_tab(), NO_LONGER as usize, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_words_after_what_windows_was_going_to_run_are_kept() {
        let line = r#""C:\Program Files\Rocker\Rocker Starter.exe" "C:\WINDOWS\system32\taskmgr.exe" /4"#;
        let handed = after_first(line);
        assert_eq!(handed, r#""C:\WINDOWS\system32\taskmgr.exe" /4"#);
        assert_eq!(after_first(handed), "/4");
        assert_eq!(after_first(r#"C:\somewhere\else.exe /4 "two words""#), r#"/4 "two words""#);
        assert_eq!(after_first(r"C:\a\starter.exe C:\b.exe"), r"C:\b.exe");
        assert_eq!(after_first(r"C:\b.exe"), "");
        assert_eq!(after_first(r#""C:\a b\starter.exe""#), "");
    }

    #[test]
    fn windows_own_is_the_one_in_the_folder_windows_names() {
        let own = windows_own().unwrap();
        assert!(own.is_absolute() && own.is_file(), "{own:?}");
        assert_eq!(own.file_name().unwrap(), "Taskmgr.exe");
    }
}
