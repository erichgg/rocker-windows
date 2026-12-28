//! Close, end, and open again. Each process is checked by its number and when it started, on the same open handle that
//! ends it, so a number Windows has used again can't take the wrong program down. Windows' own parts are refused here,
//! whatever the screen asks for.

use std::collections::{HashMap, HashSet};
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::apps::{Kind, Names, Sorted};
use super::read::{self, wide};
use super::{Key, SHARED};
use crate::error::{Error, Result};
use crate::fake;

/// What to open to get an ended app back.
#[derive(Debug, Clone, PartialEq)]
pub enum Again {
    Program(String),
    /// An app from the Store has to be opened by its own name.
    Store(String),
}

#[derive(Debug, Default)]
pub struct Ended {
    pub ended: Vec<Key>,
    /// Windows wants an administrator for these.
    pub admin: Vec<Key>,
    /// Still running for another reason, and why.
    pub failed: Vec<(Key, String)>,
}

/// What each running process is, right now. Never what the screen showed a moment ago.
struct Now {
    list: HashMap<Key, One>,
}

struct One {
    kind: Kind,
    app: String,
    /// The number of what started it, which may have ended since.
    parent: u32,
    /// What started it, when that's still running.
    above: Option<Key>,
    /// The app's own program, or an agent's.
    main: bool,
    agent: bool,
}

impl Now {
    fn look() -> Result<Now> {
        let raw = read::processes()?;
        let sorted = Names::default().sort(&raw.processes, Duration::from_secs(1));
        let one = |(p, s): (&read::RawProcess, Sorted)| {
            (p.key, One { kind: s.kind, app: s.app, parent: p.parent, above: s.above, main: s.main, agent: s.agent })
        };
        Ok(Now { list: raw.processes.iter().zip(sorted).map(one).collect() })
    }

    /// The ones that are still running, and nothing at all if any of them is Windows' own or this program.
    fn allow(&self, keys: &[Key]) -> Result<Vec<Key>> {
        let here: Vec<Key> = keys.iter().copied().filter(|k| self.list.contains_key(k)).collect();
        for k in &here {
            let One { kind, app, .. } = &self.list[k];
            match kind {
                _ if k.id == std::process::id() => return Err(Error::Refused("this is the program you're looking at".into())),
                Kind::Own => return Err(Error::Refused("Rocker closes with Quit, by the clock".into())),
                Kind::Windows | Kind::Shared => {
                    let what = if app == SHARED { SHARED } else { "that" };
                    return Err(Error::Refused(format!("{what} is part of Windows, which needs it")));
                }
                _ => {}
            }
        }
        Ok(here)
    }
}

/// With the stand-ins on, nothing on this PC is touched. What would have happened is written down instead.
fn pretend(what: &str, keys: &[Key]) -> bool {
    let Some(folder) = fake::folder() else { return false };
    let ids: Vec<String> = keys.iter().map(|k| k.id.to_string()).collect();
    fake::note(&folder, &format!("pc {what} {}", ids.join(" ")));
    true
}

/// Ask an app to close, the way its own X does, so it can still ask him to save. Returns how many windows were asked.
/// None means it has no window, only an icon by the clock or nothing at all.
pub fn close(keys: &[Key]) -> Result<usize> {
    if pretend("close", keys) {
        return Ok(1);
    }
    let here = Now::look()?.allow(keys)?;
    let windows = windows_of(&here);
    for w in &windows {
        unsafe { PostMessageW(*w as HWND, WM_CLOSE, 0, 0) };
    }
    Ok(windows.len())
}

/// Which of these are still running.
pub fn still_running(keys: &[Key]) -> Result<Vec<Key>> {
    let here: HashSet<Key> = read::processes()?.processes.iter().map(|p| p.key).collect();
    Ok(keys.iter().copied().filter(|k| here.contains(k)).collect())
}

/// Bring the app's window to the front, for one that's asking him something.
pub fn show(keys: &[Key]) -> bool {
    if pretend("show", keys) {
        return true;
    }
    let Some(w) = windows_of(keys).first().copied() else { return false };
    unsafe {
        if IsIconic(w as HWND) != 0 {
            ShowWindow(w as HWND, SW_RESTORE);
        }
        SetForegroundWindow(w as HWND) != 0
    }
}

/// The main windows these processes have open. Handles as numbers, so they can go between threads.
fn windows_of(keys: &[Key]) -> Vec<isize> {
    struct Search {
        ids: HashSet<u32>,
        found: Vec<isize>,
    }
    unsafe extern "system" fn each(w: HWND, search: LPARAM) -> i32 {
        let search = unsafe { &mut *(search as *mut Search) };
        let mut id = 0;
        unsafe { GetWindowThreadProcessId(w, &mut id) };
        // The ones with an owner are its boxes, and they close with it.
        if search.ids.contains(&id) && unsafe { IsWindowVisible(w) != 0 && GetWindow(w, GW_OWNER).is_null() } {
            search.found.push(w as isize);
        }
        1
    }
    let mut search = Search { ids: keys.iter().map(|k| k.id).collect(), found: Vec::new() };
    unsafe { EnumWindows(Some(each), &raw mut search as LPARAM) };
    search.found
}

/// End these at once. What they started since, and would leave behind, goes with them.
pub fn end(keys: &[Key]) -> Result<Ended> {
    if pretend("end", keys) {
        return Ok(Ended { ended: keys.to_vec(), ..Ended::default() });
    }
    end_these(Now::look()?.allow(keys)?)
}

/// Stop one job: the first program of it, and everything that has started since. The chat it's for and the app the chat is in
/// go on, and so does any other app that's open on the screen because of it. None when the job has finished by itself.
pub fn stop_job(root: Key) -> Result<Option<Ended>> {
    if pretend("stop job", &[root]) {
        return Ok(Some(Ended { ended: vec![root], ..Ended::default() }));
    }
    let now = Now::look()?;
    let Some(first) = now.list.get(&root) else { return Ok(None) };
    let itself = |one: &One| one.agent || one.kind == Kind::Agents && one.main;
    if itself(first) || !first.kind.can_end() {
        return Err(Error::Refused("that isn't a job. It's a chat, or the app the chat is in".into()));
    }
    let mut tree = vec![root];
    let mut at = 0;
    while at < tree.len() {
        let above = Some(tree[at]);
        for (k, one) in now.list.iter().filter(|(_, one)| one.above == above) {
            let opened = one.kind == Kind::App && one.main && one.app != first.app && !windows_of(&[*k]).is_empty();
            if one.kind.can_end() && !(one.kind == Kind::Agents && one.main && !one.agent) && !opened && !tree.contains(k) {
                tree.push(*k);
            }
        }
        at += 1;
    }
    end_these(tree).map(Some)
}

fn end_these(mut next: Vec<Key>) -> Result<Ended> {
    let mut done = Ended::default();
    let mut tried: HashSet<Key> = HashSet::new();
    // An app that's still starting things gets three rounds, and then it's told what's left.
    for _ in 0..3 {
        // The oldest first, because it's the one that would start the others again.
        next.sort_by_key(|k| k.born);
        for k in std::mem::take(&mut next) {
            tried.insert(k);
            match end_one(k) {
                Ok(()) => done.ended.push(k),
                Err(ERROR_ACCESS_DENIED) => done.admin.push(k),
                Err(code) => done.failed.push((k, std::io::Error::from_raw_os_error(code as i32).to_string())),
            }
        }
        let ended: HashMap<u32, i64> = done.ended.iter().map(|k| (k.id, k.born)).collect();
        // Only helpers it left behind. An app he opened from it is its own app, and stays.
        let left = |k: &Key, one: &One| {
            matches!(one.kind, Kind::Left | Kind::Agents) && !tried.contains(k) && ended.get(&one.parent).is_some_and(|born| *born <= k.born)
        };
        next = Now::look()?.list.iter().filter(|(k, one)| left(k, one)).map(|(k, _)| *k).collect();
        if next.is_empty() {
            break;
        }
    }
    Ok(done)
}

fn end_one(k: Key) -> std::result::Result<(), u32> {
    unsafe {
        let p = OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, k.id);
        if p.is_null() {
            return match GetLastError() {
                ERROR_INVALID_PARAMETER => Ok(()), // it ended by itself
                code => Err(code),
            };
        }
        let result = (|| {
            if born(p) != Some(k.born) {
                return Ok(()); // the one he meant has gone, and this is another
            }
            let mut critical = 0;
            let asked = IsProcessCritical(p, &mut critical) != 0;
            if critical != 0 {
                return Err(ERROR_NOT_SUPPORTED); // Windows stops the whole PC if one of these ends
            }
            // Both calls refuse one that's ending by itself just then, such as the console of a program that has just ended.
            if !asked || TerminateProcess(p, 1) == 0 {
                let code = GetLastError();
                return if WaitForSingleObject(p, 1000) == WAIT_OBJECT_0 { Ok(()) } else { Err(code) };
            }
            if WaitForSingleObject(p, 5000) == WAIT_OBJECT_0 { Ok(()) } else { Err(ERROR_TIMEOUT) }
        })();
        CloseHandle(p);
        result
    }
}

fn born(process: HANDLE) -> Option<i64> {
    unsafe {
        let (mut from, mut a, mut b, mut c): (FILETIME, FILETIME, FILETIME, FILETIME) = zeroed();
        let good = GetProcessTimes(process, &mut from, &mut a, &mut b, &mut c) != 0;
        good.then_some((from.dwHighDateTime as i64) << 32 | from.dwLowDateTime as i64)
    }
}

/// What to open to get this app back. Ask before ending it.
pub fn again(program: Option<&str>, keys: &[Key]) -> Option<Again> {
    if program.is_some_and(|p| p.to_lowercase().contains("\\windowsapps\\")) {
        return keys.iter().find_map(|k| store_name(k.id)).map(Again::Store);
    }
    program.map(|p| Again::Program(p.into()))
}

fn store_name(id: u32) -> Option<String> {
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if p.is_null() {
            return None;
        }
        let (mut text, mut length) = ([0u16; 256], 256);
        let good = GetApplicationUserModelId(p, &mut length, text.as_mut_ptr()) == 0;
        CloseHandle(p);
        good.then(|| String::from_utf16_lossy(&text[..(length as usize).saturating_sub(1)]))
    }
}

pub fn open_again(what: &Again) -> Result<()> {
    match what {
        Again::Program(path) => open(path, "", path.rsplit_once('\\').map(|(f, _)| f), false),
        Again::Store(name) => open(&format!("shell:AppsFolder\\{name}"), "", None, false),
    }
}

/// Show the folder a program is in, with the program chosen.
pub fn open_folder(program: &str) -> Result<()> {
    open("explorer.exe", &format!("/select,\"{program}\""), None, false)
}

/// Run what he typed, the way Windows' own Run box does: a program, a folder, a page, or a command with its words.
pub fn run(line: &str, admin: bool) -> Result<()> {
    let line = expand(line.trim());
    let (program, words) = split(&line);
    if program.is_empty() {
        return Err(Error::Invalid("type what to run first".into()));
    }
    let home = std::env::var("USERPROFILE").ok();
    open(program, words, home.as_deref(), admin)
}

/// The program, and everything after it. A path with spaces works without quotes when it's a real one.
fn split(line: &str) -> (&str, &str) {
    if let Some(rest) = line.strip_prefix('"') {
        return rest.split_once('"').map_or((rest, ""), |(p, w)| (p, w.trim_start()));
    }
    if std::path::Path::new(line).exists() {
        return (line, "");
    }
    line.split_once(' ').map_or((line, ""), |(p, w)| (p, w.trim_start()))
}

/// `%APPDATA%` and the like.
pub(super) fn expand(text: &str) -> String {
    let mut out = [0u16; 4096];
    let n = unsafe {
        windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW(wide(text).as_ptr(), out.as_mut_ptr(), out.len() as u32)
    };
    if n == 0 || n as usize > out.len() { text.into() } else { String::from_utf16_lossy(&out[..n as usize - 1]) }
}

/// Open something, with Windows' one administrator prompt if that's asked for.
pub fn open(what: &str, words: &str, folder: Option<&str>, admin: bool) -> Result<()> {
    if let Some(home) = fake::folder() {
        fake::note(&home, &format!("pc open {what} | {words}{}", if admin { " | as administrator" } else { "" }));
        return Ok(());
    }
    let (what, words, folder) = (wide(what), wide(words), folder.map(wide));
    let verb = wide("runas");
    let mut ask = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // Without this Windows would show a box of its own when it can't. The page says so instead.
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: if admin { verb.as_ptr() } else { null() },
        lpFile: what.as_ptr(),
        lpParameters: words.as_ptr(),
        lpDirectory: folder.as_ref().map_or(null(), |f| f.as_ptr()),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut ask) } != 0 {
        return Ok(());
    }
    match unsafe { GetLastError() } {
        ERROR_CANCELLED => Err(Error::Refused("you said No to the administrator prompt".into())),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Err(Error::NotFound("Windows can't find that. Check the spelling".into())),
        code => Err(Error::Windows { what: "opening it", code }),
    }
}

/// The processes to end, as words on a command line, for the copy of this program that runs as administrator.
pub fn as_words(keys: &[Key]) -> String {
    keys.iter().map(|k| format!("{}:{}", k.id, k.born)).collect::<Vec<_>>().join(",")
}

pub fn from_words(text: &str) -> Option<Vec<Key>> {
    text.split(',').map(|one| one.split_once(':').and_then(|(id, born)| Some(Key { id: id.parse().ok()?, born: born.parse().ok()? }))).collect()
}

/// An administrator can end a service only after asking Windows for this right.
pub fn take_admin_rights() {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token) == 0 {
            return;
        }
        let mut one = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: zeroed(), Attributes: SE_PRIVILEGE_ENABLED }] };
        if LookupPrivilegeValueW(null(), wide("SeDebugPrivilege").as_ptr(), &mut one.Privileges[0].Luid) != 0 {
            AdjustTokenPrivileges(token, 0, &one, 0, null_mut(), null_mut());
        }
        CloseHandle(token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only asks. Nothing here goes on to end anything.
    #[test]
    fn every_part_of_windows_is_refused() {
        let now = Now::look().unwrap();
        let raw = read::processes().unwrap();
        for must in ["System", "csrss.exe", "winlogon.exe", "services.exe", "lsass.exe", "dwm.exe", "explorer.exe", "svchost.exe", "MsMpEng.exe"] {
            for p in raw.processes.iter().filter(|p| p.name.eq_ignore_ascii_case(must) && now.list.contains_key(&p.key)) {
                assert!(now.allow(&[p.key]).is_err(), "{must} could have been ended");
            }
        }
        let me = Key { id: std::process::id(), ..raw.processes.iter().find(|p| p.key.id == std::process::id()).unwrap().key };
        assert!(now.allow(&[me]).is_err());
        // One of them in a list refuses the whole list, and one that's gone is left out.
        let system = raw.processes.iter().find(|p| p.key.id == 4).unwrap().key;
        assert!(now.allow(&[Key { id: 1, born: 1 }, system]).is_err());
        assert_eq!(now.allow(&[Key { id: 1, born: 1 }]).unwrap(), []);
        assert!(!Kind::Windows.can_end() && !Kind::Shared.can_end() && !Kind::Own.can_end());
    }

    #[test]
    fn what_he_types_is_split_like_the_run_box() {
        assert_eq!(split("notepad"), ("notepad", ""));
        assert_eq!(split("ping 1.1.1.1 -n 2"), ("ping", "1.1.1.1 -n 2"));
        assert_eq!(split("\"C:\\Some App\\a.exe\" /x \"b c\""), ("C:\\Some App\\a.exe", "/x \"b c\""));
        assert_eq!(split("C:\\Program Files"), ("C:\\Program Files", ""));
        assert!(expand("%SystemRoot%\\notepad.exe").to_lowercase().ends_with(":\\windows\\notepad.exe"));
        assert!(run("  ", false).is_err());
    }

    #[test]
    fn processes_survive_the_command_line() {
        let keys = vec![Key { id: 12, born: 133_000_000_000_000_000 }, Key { id: 4, born: 1 }];
        assert_eq!(from_words(&as_words(&keys)), Some(keys));
        assert_eq!(from_words("12"), None);
        assert_eq!(from_words(""), None);
    }
}
