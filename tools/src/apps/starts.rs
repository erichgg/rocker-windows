//! What starts with Windows, and turning it off and on. Windows keeps the list in five places, and its own Task Manager
//! leaves out one of them, the scheduled tasks.
//!
//! Where the entries are is documented. UNDOCUMENTED: the switches beside them, which Task Manager writes. Each change is
//! read back, and if it didn't take, the page says so.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{E_ACCESSDENIED, FILETIME, VARIANT_BOOL};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::System::Registry::{REG_BINARY, REG_DWORD};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::TaskScheduler::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink};
use windows::core::{BSTR, HSTRING, Interface, Result};

use super::reg::{Hive, Pc, one};

const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_32: &str = "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Run";
const SWITCHES: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved";
const STORE: &str = "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel\\SystemAppData";

#[derive(Debug, Clone, PartialEq)]
pub enum How {
    /// For him only, and which list its switch is in.
    App(&'static str),
    /// For everyone who uses this PC, so changing it needs an administrator.
    Everyone(&'static str),
    Folder,
    FolderForEveryone,
    /// Where it is among the scheduled tasks.
    Task(String),
    /// An app from the Store, by its family.
    Store(String),
}

impl How {
    pub fn text(&self) -> &'static str {
        match self {
            How::App(_) => "Added by the app",
            How::Everyone(_) => "Added for everyone on this PC",
            How::Folder | How::FolderForEveryone => "In the Startup folder",
            How::Task(_) => "A scheduled task",
            How::Store(_) => "Added by the app, from the Store",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Start {
    pub entry: String,
    pub how: How,
    pub on: bool,
    /// In lower case: a program, or a line in the Start menu by its id. None when its command doesn't name one.
    pub program: Option<String>,
}

/// The two Startup folders: his, and everyone's.
pub fn folders() -> [Option<PathBuf>; 2] {
    ["APPDATA", "ProgramData"].map(|base| Some(PathBuf::from(std::env::var_os(base)?).join("Microsoft\\Windows\\Start Menu\\Programs\\Startup")))
}

/// Everything but the scheduled tasks. Needs COM on this thread.
pub fn read(pc: &Pc, folders: &[Option<PathBuf>; 2]) -> Vec<Start> {
    let mut found = vec![];
    for (hive, his) in [(&pc.him, true), (&pc.everyone, false)] {
        for (key, list) in [(RUN, "Run"), (RUN_32, "Run32")] {
            for v in hive.open(key).map(|k| k.values()).unwrap_or_default() {
                let how = if his { How::App(list) } else { How::Everyone(list) };
                found.push(Start { on: is_on(hive, list, &v.name), program: super::opened_by(&v.text()), entry: v.name, how });
            }
        }
    }
    for (folder, hive, how) in [(&folders[0], &pc.him, How::Folder), (&folders[1], &pc.everyone, How::FolderForEveryone)] {
        let files = folder.iter().filter_map(|f| std::fs::read_dir(f).ok()).flatten().flatten().map(|f| f.path());
        for file in files.filter(|f| f.file_name().is_some_and(|n| n != "desktop.ini")) {
            let entry = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let program = target(&file).unwrap_or_else(|| file.to_string_lossy().into_owned());
            found.push(Start { on: is_on(hive, "StartupFolder", &entry), entry, how: how.clone(), program: Some(program.to_lowercase()) });
        }
    }
    found.extend(store(&pc.him));
    found
}

/// Windows' own switch for an entry. With none written, it's on.
fn is_on(hive: &Hive, list: &str, entry: &str) -> bool {
    let switches = hive.open(&format!("{SWITCHES}\\{list}")).map(|k| k.values()).unwrap_or_default();
    one(&switches, entry).and_then(|v| v.bytes.first()).is_none_or(|b| b & 1 == 0)
}

/// Apps from the Store say in their own setup that they can start with Windows, and Windows keeps the switch here.
fn store(him: &Hive) -> Vec<Start> {
    let Some(all) = him.open(STORE) else { return vec![] };
    let mut found = vec![];
    for family in all.keys() {
        let Some(app) = all.inside(&family) else { continue };
        for task in app.keys() {
            let has = app.inside(&task).map(|k| k.values()).unwrap_or_default();
            // 2 and 4 are on, by him and by the PC's rules. The rest are ways of being off.
            if let (Some(state), Some(_)) = (one(&has, "State").and_then(|v| v.number()), one(&has, "UserEnabledStartupOnce")) {
                found.push(Start { entry: task, how: How::Store(family.to_lowercase()), on: matches!(state, 2 | 4), program: None });
            }
        }
    }
    found
}

/// What a shortcut opens: a program, or a line in the Start menu by its id.
pub fn target(file: &Path) -> Option<String> {
    if !file.extension()?.eq_ignore_ascii_case("lnk") {
        return None;
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(file.as_os_str()), STGM_READ).ok()?;
        let mut path = [0u16; 1024];
        link.GetPath(&mut path, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32).ok()?;
        let mut words = [0u16; 2048];
        let _ = link.GetArguments(&mut words);
        let text = |t: &[u16]| String::from_utf16_lossy(&t[..t.iter().position(|c| *c == 0).unwrap_or(t.len())]);
        let path = text(&path);
        (!path.is_empty()).then(|| super::what_opens(super::expand(&path), &text(&words)))
    }
}

unsafe fn scheduler() -> Result<ITaskService> {
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let none = VARIANT::default();
        service.Connect(&none, &none, &none, &none)?;
        Ok(service)
    }
}

/// Tasks that run at sign-in or when the PC starts. Windows' own hundreds are left out. Needs COM on this thread.
pub fn tasks() -> Result<Vec<Start>> {
    unsafe {
        let service = scheduler()?;
        let (mut found, mut folders) = (vec![], vec![service.GetFolder(&BSTR::from("\\"))?]);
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
                // One that can't be read says nothing about the others.
                if let Ok(Some(one)) = tasks.get_Item(&VARIANT::from(i)).and_then(|t| task(&t)) {
                    found.push(one);
                }
            }
        }
        Ok(found)
    }
}

unsafe fn task(task: &IRegisteredTask) -> Result<Option<Start>> {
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
        let (mut command, mut words) = (BSTR::new(), BSTR::new());
        if let Ok(program) = what.Actions()?.get_Item(1).and_then(|a| a.cast::<IExecAction>()) {
            program.Path(&mut command)?;
            program.Arguments(&mut words)?;
        }
        let program = super::program_in(&command.to_string()).map(|p| super::what_opens(p, &words.to_string()).to_lowercase());
        Ok(Some(Start { entry: task.Name()?.to_string(), how: How::Task(task.Path()?.to_string()), on: task.Enabled()?.as_bool(), program }))
    }
}

/// Turn one on or off, the way Task Manager does. The error is what to tell him.
pub fn set(pc: &Pc, start: &Start, on: bool) -> std::result::Result<(), String> {
    let admin = || "This one is for everyone on the PC, so it takes an administrator. Task Manager can change it.".to_string();
    let done = match &start.how {
        How::App(list) => switch(&pc.him, list, &start.entry, on),
        How::Folder => switch(&pc.him, "StartupFolder", &start.entry, on),
        How::Everyone(list) => switch(&pc.everyone, list, &start.entry, on),
        How::FolderForEveryone => switch(&pc.everyone, "StartupFolder", &start.entry, on),
        How::Store(family) => {
            let key = format!("{STORE}\\{family}\\{}", start.entry);
            pc.him.write(&key, "State", REG_DWORD, &(if on { 2u32 } else { 1 }).to_le_bytes())
        }
        How::Task(path) => unsafe {
            scheduler().and_then(|s| {
                let (folder, name) = path.rsplit_once('\\').unwrap_or(("", path));
                let folder = s.GetFolder(&BSTR::from(if folder.is_empty() { "\\" } else { folder }))?;
                let task = folder.GetTask(&BSTR::from(name))?;
                task.SetEnabled(VARIANT_BOOL::from(on))?;
                if task.Enabled()?.as_bool() == on { Ok(()) } else { Err(E_ACCESSDENIED.into()) }
            })
        },
    };
    done.map_err(|e| if e.code() == E_ACCESSDENIED { admin() } else { "Windows didn’t change the startup setting.".to_string() })?;
    let now = match &start.how {
        How::App(list) => is_on(&pc.him, list, &start.entry),
        How::Folder => is_on(&pc.him, "StartupFolder", &start.entry),
        How::Everyone(list) => is_on(&pc.everyone, list, &start.entry),
        How::FolderForEveryone => is_on(&pc.everyone, "StartupFolder", &start.entry),
        How::Store(family) => store(&pc.him).iter().any(|s| s.entry == start.entry && s.how == How::Store(family.clone()) && s.on),
        How::Task(_) => on,
    };
    if now == on { Ok(()) } else { Err("Windows didn’t change the startup setting.".into()) }
}

/// Twelve bytes: on or off, and when it was turned off.
fn switch(hive: &Hive, list: &str, entry: &str, on: bool) -> Result<()> {
    let mut bytes = [0u8; 12];
    bytes[0] = if on { 2 } else { 3 };
    if !on {
        let FILETIME { dwLowDateTime: low, dwHighDateTime: high } = unsafe { GetSystemTimeAsFileTime() };
        bytes[4..8].copy_from_slice(&low.to_le_bytes());
        bytes[8..].copy_from_slice(&high.to_le_bytes());
    }
    hive.write(&format!("{SWITCHES}\\{list}"), entry, REG_BINARY, &bytes)
}

/// Make an app that never offered to start with Windows do it anyway. From then on it's a switch like the others.
pub fn add(pc: &Pc, name: &str, program: &str) -> std::result::Result<Start, String> {
    let failed = |_| "Windows didn’t change the startup setting.".to_string();
    pc.him.write_text(RUN, name, &format!("\"{program}\"")).map_err(failed)?;
    let start = Start { entry: name.into(), how: How::App("Run"), on: true, program: Some(program.to_lowercase()) };
    set(pc, &start, true)?;
    Ok(start)
}
