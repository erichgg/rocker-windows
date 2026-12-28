//! What starts with Windows. Windows keeps the list in five places, and its own Task Manager leaves out one of them, the
//! scheduled tasks. This only reads.

use std::path::Path;
use std::ptr::null_mut;

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, STGM_READ};
use windows::Win32::System::TaskScheduler::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink};
use windows::core::{BSTR, HSTRING, Interface};
use windows_sys::Win32::System::Registry::*;

use super::act::expand;
use super::apps::{self, Belongs};
use super::read::{self, wide};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// For him only, and the app put it there.
    App,
    /// For everyone who uses this PC, so changing it needs an administrator.
    Everyone,
    Folder,
    Task,
    /// An app from the Store.
    Store,
}

impl How {
    pub fn text(self) -> &'static str {
        match self {
            How::App => "Added by the app",
            How::Everyone => "Added for everyone on this PC",
            How::Folder => "Startup folder",
            How::Task => "Scheduled task",
            How::Store => "Added by the app, from the Store",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Start {
    pub name: String,
    pub how: How,
    pub on: bool,
    pub program: Option<String>,
    /// The app on the page this belongs to, for what it's using now.
    pub app: Option<String>,
    pub part_of_windows: bool,
}

/// Something in one of the lists, before it has a plain name.
struct Found {
    entry: String,
    command: String,
    how: How,
    on: bool,
}

const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_32: &str = "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Run";
const APPROVED: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved";
const STORE: &str = "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel\\SystemAppData";

/// The ones that are on first, by name.
pub fn list() -> Vec<Start> {
    #[cfg(not(feature = "released"))]
    if crate::fake::on() {
        return vec![Start { name: "Fixture task".into(), how: How::Task, on: true, program: None, app: None, part_of_windows: false }];
    }
    let mut found = Vec::new();
    for (root, how) in [(HKEY_CURRENT_USER, How::App), (HKEY_LOCAL_MACHINE, How::Everyone)] {
        for (key, switches) in [(RUN, "Run"), (RUN_32, "Run32")] {
            for (entry, command) in values(root, key) {
                let on = is_on(root, switches, &entry);
                found.push(Found { entry, command: text_of(&command), how, on });
            }
        }
    }
    let folders = [("APPDATA", HKEY_CURRENT_USER), ("ProgramData", HKEY_LOCAL_MACHINE)];
    found.extend(with_com(|| {
        let mut found = Vec::new();
        for (base, root) in folders {
            let Ok(base) = std::env::var(base) else { continue };
            let folder = Path::new(&base).join("Microsoft\\Windows\\Start Menu\\Programs\\Startup");
            for file in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|f| f.path()) {
                let Some(name) = file.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| n != "desktop.ini") else { continue };
                let command = target(&file).unwrap_or_else(|| file.to_string_lossy().into_owned());
                let entry = name.rsplit_once('.').map_or(name.as_str(), |(n, _)| n).to_string();
                found.push(Found { entry, command, how: How::Folder, on: is_on(root, "StartupFolder", &name) });
            }
        }
        found.extend(unsafe { tasks() }.unwrap_or_default());
        found
    }));
    found.extend(store());

    let mut list: Vec<Start> = found.into_iter().map(name).collect();
    // Two that are on for one app need telling apart.
    let names: Vec<(String, bool)> = list.iter().map(|s| (s.name.clone(), s.on)).collect();
    for s in list.iter_mut().filter(|s| names.iter().filter(|(n, on)| *n == s.name && *on == s.on).count() > 1) {
        let about = s.program.as_deref().map(read::about).unwrap_or_default().description.replace(" (x64)", "");
        if !about.is_empty() && about != s.name {
            s.name = if about.contains(&s.name) { about } else { format!("{}: {about}", s.name) };
        }
    }
    list.sort_by(|a, b| b.on.cmp(&a.on).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    list.dedup_by(|a, b| a.name == b.name && a.how == b.how && a.on == b.on && a.program == b.program);
    list
}

fn name(f: Found) -> Start {
    // Some shortcuts only have Windows open an app, so the program in them says nothing about it.
    let program = program_in(&f.command).filter(|p| !p.to_lowercase().ends_with("\\explorer.exe"));
    let belongs = match f.how {
        // Its command is the Store's own name for it, such as SpotifyAB.SpotifyMusic_zpdnekdrzrea0.
        How::Store => apps::belongs(Some(&format!("c:\\program files\\windowsapps\\{0}\\{0}", f.command)), &f.command),
        _ => apps::belongs(program.as_deref(), &f.entry),
    };
    let (name, app) = match belongs {
        Belongs::App(app) if f.how == How::Store && app.contains('.') => (plain_package(&f.command), None),
        Belongs::App(app) => (app.clone(), Some(app)),
        Belongs::Windows | Belongs::Helper if f.how == How::Store => (plain_package(&f.command), None),
        Belongs::Windows if f.entry == "SecurityHealth" => ("Windows Security icon".into(), None),
        Belongs::Windows | Belongs::Helper => (f.entry.clone(), None),
    };
    let part_of_windows = program.is_some() && matches!(apps::belongs(program.as_deref(), &f.entry), Belongs::Windows) && f.how != How::Store
        || f.how == How::Store && f.command.starts_with("MicrosoftWindows.");
    Start { name, how: f.how, on: f.on, program, app, part_of_windows }
}

/// `Microsoft.WindowsTerminal_8wekyb3d8bbwe` as "Windows Terminal".
fn plain_package(package: &str) -> String {
    let name = package.split('_').next().unwrap_or(package);
    let name = name.rsplit('.').next().unwrap_or(name);
    let mut out = String::new();
    for (i, c) in name.char_indices() {
        if i > 0 && c.is_uppercase() && out.ends_with(|p: char| p.is_lowercase()) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// The program in a command, with or without quotes.
fn program_in(command: &str) -> Option<String> {
    let command = expand(command.trim());
    if let Some(rest) = command.strip_prefix('"') {
        return rest.split('"').next().filter(|p| !p.is_empty()).map(String::from);
    }
    let low = command.to_lowercase();
    let end = [".exe", ".cmd", ".bat", ".vbs", ".lnk", ".ps1"].iter().filter_map(|e| Some(low.find(e)? + e.len())).min();
    Some(command[..end.unwrap_or(command.len()).min(command.len())].to_string()).filter(|p| !p.is_empty())
}

/// Windows' own switch for an entry. With none written, it's on.
fn is_on(root: HKEY, list: &str, entry: &str) -> bool {
    let switches = values(root, &format!("{APPROVED}\\{list}"));
    switches.iter().find(|(n, _)| n.eq_ignore_ascii_case(entry)).and_then(|(_, v)| v.first()).is_none_or(|b| b & 1 == 0)
}

fn text_of(bytes: &[u8]) -> String {
    let text: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
    String::from_utf16_lossy(&text)
}

struct Opened(HKEY);

impl Opened {
    fn open(root: HKEY, path: &str) -> Option<Opened> {
        let mut key = null_mut();
        (unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_READ | KEY_WOW64_64KEY, &mut key) } == 0).then_some(Opened(key))
    }

    fn keys(&self) -> Vec<String> {
        let mut found = Vec::new();
        for i in 0.. {
            let (mut name, mut length) = ([0u16; 260], 260);
            if unsafe { RegEnumKeyExW(self.0, i, name.as_mut_ptr(), &mut length, null_mut(), null_mut(), null_mut(), null_mut()) } != 0 {
                break;
            }
            found.push(String::from_utf16_lossy(&name[..length as usize]));
        }
        found
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

fn values(root: HKEY, path: &str) -> Vec<(String, Vec<u8>)> {
    let Some(key) = Opened::open(root, path) else { return Vec::new() };
    let mut found = Vec::new();
    for i in 0.. {
        let (mut name, mut length) = ([0u16; 1024], 1024);
        let (mut data, mut size) = (vec![0u8; 8192], 8192);
        if unsafe { RegEnumValueW(key.0, i, name.as_mut_ptr(), &mut length, null_mut(), null_mut(), data.as_mut_ptr(), &mut size) } != 0 {
            break;
        }
        data.truncate(size as usize);
        found.push((String::from_utf16_lossy(&name[..length as usize]), data));
    }
    found
}

/// Apps from the Store say in their own setup that they can start with Windows, and Windows keeps the switch here.
fn store() -> Vec<Found> {
    let Some(all) = Opened::open(HKEY_CURRENT_USER, STORE) else { return Vec::new() };
    let mut found = Vec::new();
    for package in all.keys() {
        let Some(inside) = Opened::open(HKEY_CURRENT_USER, &format!("{STORE}\\{package}")) else { continue };
        for task in inside.keys() {
            let has = values(HKEY_CURRENT_USER, &format!("{STORE}\\{package}\\{task}"));
            let one = |name: &str| has.iter().find(|(n, _)| n == name).and_then(|(_, v)| Some(u32::from_le_bytes(v.get(..4)?.try_into().ok()?)));
            // 2 and 4 are on, by him and by the PC's rules. The rest are ways of being off.
            if let (Some(state), Some(_)) = (one("State"), one("UserEnabledStartupOnce")) {
                found.push(Found { entry: task, command: package.clone(), how: How::Store, on: matches!(state, 2 | 4) });
            }
        }
    }
    found
}

fn with_com<T: Default>(work: impl FnOnce() -> T) -> T {
    unsafe {
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let done = work();
        if started.is_ok() {
            CoUninitialize();
        }
        done
    }
}

/// What a shortcut opens.
fn target(file: &Path) -> Option<String> {
    if !file.extension()?.eq_ignore_ascii_case("lnk") {
        return None;
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(file.as_os_str()), STGM_READ).ok()?;
        let mut path = [0u16; 1024];
        link.GetPath(&mut path, null_mut(), SLGP_RAWPATH.0 as u32).ok()?;
        let end = path.iter().position(|c| *c == 0)?;
        (end > 0).then(|| String::from_utf16_lossy(&path[..end]))
    }
}

/// Tasks that run at sign-in or when the PC starts. Windows' own hundreds are left out.
unsafe fn tasks() -> windows::core::Result<Vec<Found>> {
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let none = VARIANT::default();
        service.Connect(&none, &none, &none, &none)?;
        let (mut found, mut folders) = (Vec::new(), vec![service.GetFolder(&BSTR::from("\\"))?]);
        while let Some(folder) = folders.pop() {
            let inner = folder.GetFolders(0)?;
            for i in 1..=inner.Count()? {
                let one = inner.get_Item(&VARIANT::from(i))?;
                if one.Path()? != "\\Microsoft" {
                    folders.push(one);
                }
            }
            let tasks = folder.GetTasks(TASK_ENUM_HIDDEN.0)?;
            for i in 1..=tasks.Count()? {
                if let Ok(task) = tasks.get_Item(&VARIANT::from(i))
                    && let Ok(Some(one)) = read_task(&task)
                {
                    found.push(one);
                }
            }
        }
        Ok(found)
    }
}

unsafe fn read_task(task: &IRegisteredTask) -> windows::core::Result<Option<Found>> {
    unsafe {
        let what = task.Definition()?;
        let triggers = what.Triggers()?;
        let (mut count, mut starts) = (0, false);
        triggers.Count(&mut count)?;
        for i in 1..=count {
            let mut kind = TASK_TRIGGER_TYPE2::default();
            triggers.get_Item(i)?.Type(&mut kind)?;
            starts |= kind == TASK_TRIGGER_LOGON || kind == TASK_TRIGGER_BOOT;
        }
        if !starts {
            return Ok(None);
        }
        let mut command = BSTR::new();
        if let Ok(program) = what.Actions()?.get_Item(1).and_then(|a| a.cast::<IExecAction>()) {
            program.Path(&mut command)?;
        }
        Ok(Some(Found { entry: task.Name()?.to_string(), command: command.to_string(), how: How::Task, on: task.Enabled()?.as_bool() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_found_in_any_command() {
        for (command, program) in [
            ("\"C:\\Program Files\\Some App\\app.exe\" --quiet", "C:\\Program Files\\Some App\\app.exe"),
            ("C:\\Program Files\\Some App\\app.exe -tray", "C:\\Program Files\\Some App\\app.exe"),
            ("C:\\tools\\start.cmd", "C:\\tools\\start.cmd"),
        ] {
            assert_eq!(program_in(command).as_deref(), Some(program));
        }
        assert_eq!(program_in(" "), None);
        assert_eq!(plain_package("Microsoft.WindowsTerminal_8wekyb3d8bbwe"), "Windows Terminal");
    }
}
