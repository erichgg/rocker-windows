//! Which app a process belongs to, by its display name. The names come from ../tools, like the volume panel's. This adds
//! the helpers that only show up around microphones, and an answer for a program that Windows won't let anyone look into.

use std::collections::HashMap;

use desk_tools::program::{file_name, name_of, path_of, says};
use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

/// Embedded browser processes inherit the parent application's identity.
const INSIDE: [&str; 6] = ["msedgewebview2.exe", "steamwebhelper.exe", "cefsharp.browsersubprocess.exe", "epicwebhelper.exe", "eacefsubprocess.exe", "qtwebengineprocess.exe"];

/// Display names for executables with misleading or overly specific file labels.
const HIS_WORDS: [(&str, &str); 3] = [("epicgameslauncher.exe", "Epic Games"), ("svchost.exe", "Windows"), ("audiodg.exe", "Windows")];

#[derive(Debug, Clone, PartialEq)]
pub struct Who {
    /// Its program file in lower case, or "process 1234" when Windows won't say.
    pub key: String,
    pub name: String,
    pub program: Option<String>,
}

/// One running program, as the list of processes has it. This works for every process, even a protected one.
#[derive(Debug, Clone)]
pub struct Process {
    pub parent: u32,
    pub file: String,
}

/// What has to be asked about one process at a time.
#[derive(Debug, Clone, Default)]
pub struct About {
    pub path: String,
    /// The product the file says it belongs to.
    pub product: Option<String>,
    /// When it started. A parent that's younger than its child is another program that was given the old one's number.
    pub born: u64,
}

pub fn processes() -> HashMap<u32, Process> {
    let mut found = HashMap::new();
    unsafe {
        let Ok(all) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let mut one = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(all, &mut one).is_ok();
        while more {
            let length = one.szExeFile.iter().position(|c| *c == 0).unwrap_or(one.szExeFile.len());
            found.insert(one.th32ProcessID, Process { parent: one.th32ParentProcessID, file: String::from_utf16_lossy(&one.szExeFile[..length]) });
            more = Process32NextW(all, &mut one).is_ok();
        }
        let _ = CloseHandle(all);
    }
    found
}

pub fn about(id: u32) -> Option<About> {
    let path = path_of(id)?;
    let product = says(&path, "ProductName");
    let mut born = FILETIME::default();
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
        let [mut a, mut b, mut c] = [FILETIME::default(); 3];
        let _ = GetProcessTimes(process, &mut born, &mut a, &mut b, &mut c);
        let _ = CloseHandle(process);
    }
    Some(About { path, product, born: (born.dwHighDateTime as u64) << 32 | born.dwLowDateTime as u64 })
}

/// The app behind this process. None when it isn't running any more.
pub fn who(id: u32, running: &HashMap<u32, Process>, about: &dyn Fn(u32) -> Option<About>) -> Option<Who> {
    let process = running.get(&id)?;
    let Some(mut app) = about(id) else {
        // A protected program, or one that's running as someone else. Its file name is all there is, and that's enough to show it.
        let stem = process.file.rsplit_once('.').map_or(process.file.as_str(), |(stem, _)| stem);
        let name = if stem.is_empty() { "A program Windows won't name".to_string() } else { called(&process.file, stem.to_string()) };
        return Some(Who { key: format!("process {id}"), name, program: None });
    };
    let mut at = id;
    for _ in 0..8 {
        let Some(parent) = running.get(&at).map(|p| p.parent).filter(|p| *p != at) else { break };
        let Some(above) = running.get(&parent).and_then(|_| about(parent)) else { break };
        if above.born > app.born || !belongs(&app, &above) {
            break;
        }
        (at, app) = (parent, above);
    }
    let name = called(file_name(&app.path), name_of(&app.path));
    Some(Who { key: app.path.to_lowercase(), name, program: Some(app.path) })
}

fn called(file: &str, own: String) -> String {
    match HIS_WORDS.iter().find(|(name, _)| name.eq_ignore_ascii_case(file)) {
        Some((_, his)) => his.to_string(),
        None => own.strip_suffix(" (Beta)").map(str::to_string).unwrap_or(own),
    }
}

/// Whether this program is only a part of the one that started it.
fn belongs(it: &About, above: &About) -> bool {
    if INSIDE.contains(&file_name(&it.path).to_lowercase().as_str()) {
        return true;
    }
    // Windows' own programs all say they're the same product, and they aren't parts of each other.
    if in_windows(&it.path) || in_windows(&above.path) {
        return false;
    }
    let folder = |path: &str| path[..path.len() - file_name(path).len()].to_lowercase();
    let same = it.product.is_some() && it.product.as_ref().map(|p| p.to_lowercase()) == above.product.as_ref().map(|p| p.to_lowercase());
    same && folder(&it.path).starts_with(&folder(&above.path))
}

pub fn in_windows(path: &str) -> bool {
    path.get(1..11).is_some_and(|start| start.eq_ignore_ascii_case(":\\windows\\"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up PC: number, parent, path, product, and when it started.
    fn pc(list: &[(u32, u32, &str, &str, u64)]) -> (HashMap<u32, Process>, HashMap<u32, About>) {
        let running = list.iter().map(|(id, parent, path, ..)| (*id, Process { parent: *parent, file: file_name(path).to_string() })).collect();
        let about = list.iter().filter(|l| !l.2.starts_with('?')).map(|(id, _, path, product, born)| (*id, About { path: path.to_string(), product: (!product.is_empty()).then(|| product.to_string()), born: *born })).collect();
        (running, about)
    }

    fn name(list: &[(u32, u32, &str, &str, u64)], id: u32) -> String {
        let (running, all) = pc(list);
        who(id, &running, &|id| all.get(&id).cloned()).unwrap().name
    }

    #[test]
    fn a_helper_goes_by_its_parent_application() {
        let call = [(1, 0, "D:\\FixtureApps\\Call\\ForumCall.exe", "Forum Call", 1), (2, 1, "D:\\FixtureApps\\Call\\media-helper.exe", "Forum Call", 2), (3, 1, "D:\\FixtureApps\\Call\\ForumCall.exe", "Forum Call", 2)];
        assert_eq!(name(&call, 2), "ForumCall");
        assert_eq!(name(&call, 3), "ForumCall");
        // These basenames exercise the shipped browser-helper and display-name mappings.
        let store = [(1, 0, "D:\\FixtureApps\\Store\\Main\\EpicGamesLauncher.exe", "Store Launcher", 1), (2, 1, "D:\\FixtureApps\\Store\\Engine\\EpicWebHelper.exe", "", 2)];
        assert_eq!(name(&store, 2), "Epic Games");
        assert_eq!(name(&[(7, 0, "D:\\FixtureApps\\Studio\\Sample Studio (Beta).exe", "Sample Studio (Beta)", 1)], 7), "Sample Studio");
    }

    #[test]
    fn a_game_is_not_the_shop_that_started_it() {
        let store = [(1, 0, "D:\\FixtureApps\\Store\\store.exe", "Game Store", 1), (2, 1, "D:\\FixtureApps\\Store\\games\\SkyTrail\\SkyTrail.exe", "Sky Trail", 2)];
        assert_eq!(name(&store, 2), "SkyTrail");
        // Windows' own all call themselves the same product.
        let windows = [(1, 0, "C:\\Windows\\none\\shell.exe", "Microsoft Windows", 1), (2, 1, "C:\\Windows\\none\\System32\\recorder.exe", "Microsoft Windows", 2)];
        assert_eq!(name(&windows, 2), "recorder");
    }

    #[test]
    fn a_protected_program_is_still_named() {
        assert_eq!(name(&[(5, 0, "?\\SkyTrail.exe", "", 1)], 5), "SkyTrail");
        let (running, _) = pc(&[(5, 0, "?\\SkyTrail.exe", "", 1)]);
        assert!(who(6, &running, &|_| None).is_none(), "one that has quit isn't anyone");
    }

    #[test]
    fn a_reused_number_is_not_a_parent() {
        let reused = [(1, 0, "D:\\FixtureApps\\Other\\other.exe", "Other", 9), (2, 1, "D:\\FixtureApps\\Store\\EpicWebHelper.exe", "", 2)];
        assert_eq!(name(&reused, 2), "EpicWebHelper");
    }

    #[test]
    fn this_program_can_be_named_for_real() {
        let me = std::process::id();
        let found = who(me, &processes(), &about).unwrap();
        assert!(found.program.is_some());
    }
}
