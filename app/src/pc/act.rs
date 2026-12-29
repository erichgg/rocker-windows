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

impl Ended {
    /// None of them was running any more.
    pub fn is_empty(&self) -> bool {
        self.ended.is_empty() && self.admin.is_empty() && self.failed.is_empty()
    }

    /// Every process it set out to end.
    pub fn all(&self) -> Vec<Key> {
        self.ended.iter().chain(&self.admin).copied().chain(self.failed.iter().map(|f| f.0)).collect()
    }
}

/// Why one didn't end, in words.
fn why(code: u32) -> String {
    match code {
        ERROR_TIMEOUT => "It didn't end within 5 seconds".into(),
        ERROR_NOT_SUPPORTED => "Windows stops the whole PC if it ends".into(),
        _ => {
            let text = std::io::Error::from_raw_os_error(code as i32).to_string();
            text.split(" (os error").next().unwrap_or_default().trim_end_matches('.').into()
        }
    }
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
    let ids: Vec<String> = keys.iter().map(|k| format!("{}:{}", k.id, k.born)).collect();
    fake::note(&folder, &format!("pc {what} {}", ids.join(" ")));
    true
}

/// What a test says goes wrong, in refuse.txt: `admin 12:34` for a process that wants an administrator, `failed 12:34 why` for
/// one that won't end, `closed 12:34` for one that has gone, and `open why` when nothing opens. `any` in place of the numbers
/// is all of them. Everything else goes well.
fn refuses(word: &str, keys: &[Key]) -> Vec<(Key, String)> {
    let text = fake::folder().and_then(|f| std::fs::read_to_string(f.join("refuse.txt")).ok()).unwrap_or_default();
    let some = |line: &str| {
        let (which, why) = line.strip_prefix(word)?.strip_prefix(' ').map(|l| l.split_once(' ').unwrap_or((l, "")))?;
        let which = if which == "any" { keys.to_vec() } else { from_words(which)? };
        Some(which.into_iter().map(|k| (k, why.to_string())).collect::<Vec<_>>())
    };
    text.lines().filter_map(some).flatten().collect()
}

fn pretended(keys: &[Key]) -> Ended {
    let mut done = Ended::default();
    let (admin, failed, closed) = (refuses("admin", keys), refuses("failed", keys), refuses("closed", keys));
    for k in keys.iter().filter(|k| !closed.iter().any(|c| c.0 == **k)) {
        match failed.iter().find(|f| f.0 == *k) {
            Some((_, why)) => done.failed.push((*k, why.clone())),
            None if admin.iter().any(|a| a.0 == *k) => done.admin.push(*k),
            None => done.ended.push(*k),
        }
    }
    done
}

/// Ask an app to close, the way its own X does, so it can still ask him to save. Returns how many windows were asked.
/// None at all when it had already closed, and none of them when it has no window, only an icon by the clock.
pub fn close(keys: &[Key]) -> Result<Option<usize>> {
    if pretend("close", keys) {
        return Ok((!pretended(keys).is_empty()).then_some(1));
    }
    close_really(keys)
}

fn close_really(keys: &[Key]) -> Result<Option<usize>> {
    let here = Now::look()?.allow(keys)?;
    if here.is_empty() {
        return Ok(None);
    }
    let windows = windows_of(&here);
    for w in &windows {
        unsafe { PostMessageW(*w as HWND, WM_CLOSE, 0, 0) };
    }
    Ok(Some(windows.len()))
}

/// Which of these are still running.
pub fn still_running(keys: &[Key]) -> Result<Vec<Key>> {
    if fake::on() {
        let left = pretended(keys);
        return Ok(keys.iter().copied().filter(|k| left.admin.contains(k) || left.failed.iter().any(|f| f.0 == *k)).collect());
    }
    running(keys)
}

/// The same from Windows' own list, whether or not the stand-ins are on. It only reads.
fn running(keys: &[Key]) -> Result<Vec<Key>> {
    let here: HashSet<Key> = read::processes()?.processes.iter().map(|p| p.key).collect();
    Ok(keys.iter().copied().filter(|k| here.contains(k)).collect())
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Front {
    Shown,
    NoWindow,
    Closed,
}

/// Bring the app's window to the front, for one that's asking him something.
pub fn show(keys: &[Key]) -> Front {
    if pretend("show", keys) {
        return if pretended(keys).is_empty() { Front::Closed } else { Front::Shown };
    }
    show_really(keys)
}

fn show_really(keys: &[Key]) -> Front {
    let Some(w) = windows_of(keys).first().copied() else {
        return if running(keys).is_ok_and(|k| k.is_empty()) { Front::Closed } else { Front::NoWindow };
    };
    unsafe {
        if IsIconic(w as HWND) != 0 {
            ShowWindow(w as HWND, SW_RESTORE);
        }
        if SetForegroundWindow(w as HWND) != 0 { Front::Shown } else { Front::NoWindow }
    }
}

/// The main windows these processes have open. Handles as numbers, so they can go between threads.
fn windows_of(keys: &[Key]) -> Vec<isize> {
    struct Search {
        ids: HashSet<u32>,
        found: Vec<(u32, isize)>,
    }
    unsafe extern "system" fn each(w: HWND, search: LPARAM) -> i32 {
        let search = unsafe { &mut *(search as *mut Search) };
        let mut id = 0;
        unsafe { GetWindowThreadProcessId(w, &mut id) };
        // The ones with an owner are its boxes, and they close with it.
        if search.ids.contains(&id) && unsafe { IsWindowVisible(w) != 0 && GetWindow(w, GW_OWNER).is_null() } {
            search.found.push((id, w as isize));
        }
        1
    }
    let mut search = Search { ids: keys.iter().map(|k| k.id).collect(), found: Vec::new() };
    unsafe { EnumWindows(Some(each), &raw mut search as LPARAM) };
    // Asked afterwards: one that's still running now had its number the whole time, so the window is its own.
    let here = if search.found.is_empty() { Vec::new() } else { running(keys).unwrap_or_default() };
    only_theirs(search.found, &here)
}

/// Leaves out the windows of a stranger that has the number of one that ended.
fn only_theirs(found: Vec<(u32, isize)>, here: &[Key]) -> Vec<isize> {
    found.into_iter().filter(|(id, _)| here.iter().any(|k| k.id == *id)).map(|(_, w)| w).collect()
}

/// End these at once. What they started since, and would leave behind, goes with them.
pub fn end(keys: &[Key]) -> Result<Ended> {
    if pretend("end", keys) {
        return Ok(pretended(keys));
    }
    end_really(keys)
}

fn end_really(keys: &[Key]) -> Result<Ended> {
    end_these(Now::look()?.allow(keys)?)
}

/// Stop one job: the first program of it, and everything that has started since. The chat it's for and the app the chat is in
/// go on, and so does any other app that's open on the screen because of it. None when the job has finished by itself.
pub fn stop_job(root: Key) -> Result<Option<Ended>> {
    if let Some(folder) = fake::folder() {
        fake::note(&folder, &format!("pc stop job {} {}", root.id, root.born));
        let outcome = std::fs::read_to_string(folder.join("stop-result.txt")).unwrap_or_default();
        let mut done = Ended::default();
        match outcome.trim() {
            "finished" => return Ok(None),
            "admin" => done.admin.push(root),
            "failed" => done.failed.push((root, "test".into())),
            _ => done = pretended(&[root]),
        }
        return Ok((!done.is_empty()).then_some(done));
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
            if one.kind.can_end() && !itself(one) && !opened && !tree.contains(k) {
                tree.push(*k);
            }
        }
        at += 1;
    }
    end_these(tree).map(Some)
}

// A parent number on its own can lead to the children of a later, unrelated
// process. Only follow late helpers born during the verified parent's life.
fn within_lifetime(child: Key, start: i64, exit: i64) -> bool {
    start <= child.born && child.born < exit
}

fn end_these(mut next: Vec<Key>) -> Result<Ended> {
    let mut done = Ended::default();
    let mut tried: HashSet<Key> = HashSet::new();
    let mut ended = HashMap::new();
    // An app that's still starting things gets three rounds, and then it's told what's left.
    for _ in 0..3 {
        // The oldest first, because it's the one that would start the others again.
        next.sort_by_key(|k| k.born);
        for k in std::mem::take(&mut next) {
            tried.insert(k);
            match end_one(k) {
                Ok(exit) => {
                    done.ended.push(k);
                    if let Some(exit) = exit {
                        ended.insert(k.id, (k.born, exit));
                    }
                }
                Err(ERROR_ACCESS_DENIED) => done.admin.push(k),
                Err(code) => done.failed.push((k, why(code))),
            }
        }
        // Only helpers it left behind. An app he opened from it is its own app, and stays.
        let left = |k: &Key, one: &One| {
            matches!(one.kind, Kind::Left | Kind::Agents) && !one.agent && !(one.kind == Kind::Agents && one.main)
                && !tried.contains(k) && ended.get(&one.parent).is_some_and(|&(start, exit)| within_lifetime(*k, start, exit))
        };
        next = Now::look()?.list.iter().filter(|(k, one)| left(k, one)).map(|(k, _)| *k).collect();
        if next.is_empty() {
            break;
        }
    }
    Ok(done)
}

fn end_one(k: Key) -> std::result::Result<Option<i64>, u32> {
    unsafe {
        let p = OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, k.id);
        if p.is_null() {
            return match GetLastError() {
                ERROR_INVALID_PARAMETER => Ok(None), // it ended by itself
                code => Err(code),
            };
        }
        let result = (|| {
            if lifetime(p).map(|t| t.0) != Some(k.born) {
                return Ok(None); // the one he meant has gone, and this is another
            }
            let mut critical = 0;
            let asked = IsProcessCritical(p, &mut critical) != 0;
            if critical != 0 {
                return Err(ERROR_NOT_SUPPORTED); // Windows stops the whole PC if one of these ends
            }
            // Both calls refuse one that's ending by itself just then, such as the console of a program that has just ended.
            if !asked || TerminateProcess(p, 1) == 0 {
                let code = GetLastError();
                return if WaitForSingleObject(p, 1000) == WAIT_OBJECT_0 { Ok(lifetime(p).map(|t| t.1)) } else { Err(code) };
            }
            if WaitForSingleObject(p, 5000) == WAIT_OBJECT_0 { Ok(lifetime(p).map(|t| t.1)) } else { Err(ERROR_TIMEOUT) }
        })();
        CloseHandle(p);
        result
    }
}

fn lifetime(process: HANDLE) -> Option<(i64, i64)> {
    unsafe {
        let (mut from, mut a, mut b, mut c): (FILETIME, FILETIME, FILETIME, FILETIME) = zeroed();
        let good = GetProcessTimes(process, &mut from, &mut a, &mut b, &mut c) != 0;
        let ticks = |t: FILETIME| (t.dwHighDateTime as i64) << 32 | t.dwLowDateTime as i64;
        good.then_some((ticks(from), ticks(a)))
    }
}

#[test]
fn job_does_not_claim_a_later_parents_children() {
    let child = |born| Key { id: 9, born };
    assert!(within_lifetime(child(15), 10, 20));
    for time in [9, 20, 21] {
        assert!(!within_lifetime(child(time), 10, 20));
    }
}

/// What to open to get this app back. Ask before ending it.
pub fn again(program: Option<&str>, keys: &[Key]) -> Option<Again> {
    if program.is_some_and(|p| p.to_lowercase().contains("\\windowsapps\\")) {
        return keys.iter().find_map(|k| store_name(*k)).map(Again::Store);
    }
    program.map(|p| Again::Program(p.into()))
}

fn store_name(k: Key) -> Option<String> {
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, k.id);
        if p.is_null() {
            return None;
        }
        let (mut text, mut length) = ([0u16; 256], 256);
        let good = lifetime(p).map(|t| t.0) == Some(k.born) && GetApplicationUserModelId(p, &mut length, text.as_mut_ptr()) == 0;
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
        let refuse = std::fs::read_to_string(home.join("refuse.txt")).unwrap_or_default();
        if admin && !refuse.is_empty() {
            // An administrator can end those.
            let left: String = refuse.lines().filter(|l| !l.starts_with("admin ")).map(|l| format!("{l}\n")).collect();
            let _ = std::fs::write(home.join("refuse.txt"), left);
        }
        return refuse.lines().find_map(|l| l.strip_prefix("open ")).map_or(Ok(()), |why| Err(Error::NotFound(why.into())));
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

    /// The stand-ins never look at what's really running, so this asks past them, and only ever about a program that isn't there.
    #[test]
    fn a_number_that_is_used_again_is_a_stranger() {
        let id = std::process::id();
        let me = read::processes().unwrap().processes.iter().find(|p| p.key.id == id).unwrap().key;
        let before = Key { born: me.born - 1, ..me };
        let drives = read::drives();
        assert!(read::program_of(me, &drives).is_some());
        assert_eq!(read::program_of(before, &drives), None);
        assert_eq!(running(&[before, me]).unwrap(), [me]);
        // Its window goes to nobody once the one he meant has gone.
        assert_eq!(only_theirs(vec![(id, 7)], &running(&[before]).unwrap()), Vec::<isize>::new());
        assert_eq!(only_theirs(vec![(id, 7)], &running(&[me]).unwrap()), [7]);
        assert_eq!(show_really(&[before]), Front::Closed);
        assert_eq!(close_really(&[before]).unwrap(), None);
        assert!(end_really(&[before]).unwrap().is_empty());
    }

    #[test]
    fn why_one_did_not_end_is_in_words() {
        for (code, has) in [(ERROR_TIMEOUT, "within 5 seconds"), (ERROR_NOT_SUPPORTED, "whole PC"), (ERROR_NOT_ENOUGH_MEMORY, "")] {
            let text = why(code);
            assert!(text.contains(has) && !text.is_empty() && !text.contains("os error") && !text.ends_with('.'), "{text}");
        }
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
