//! Tray-side owner of the optional dock. Only a tray request starts a handover.

use std::cell::Cell;
use std::io::{self, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[allow(dead_code)]
#[path = "../../dock/src/host.rs"]
pub mod wire;

// The very same restore implementation is linked into both programs.
// Losing rocker-dock.exe during repair mustn't strand the Windows bar.
#[allow(dead_code)]
#[path = "../../dock/src/taskbar.rs"]
mod taskbar;
pub use taskbar::{OWED, orphaned};
mod bar { pub(super) use windows::Win32::UI::Shell::SHAppBarMessage as send; }

pub fn rescue(home: &Path) -> bool {
    let folder = home.to_owned();
    let (send, receive) = std::sync::mpsc::channel();
    thread::spawn(move || { let _ = send.send(taskbar::rescue(&folder)); });
    receive.recv_timeout(std::time::Duration::from_secs(4)).unwrap_or(false)
}

#[path = "dock_switch.rs"]
pub mod switch;

pub const DOCK_EXITED: u32 = WM_APP + 30;
pub const START_VISIBILITY: u32 = WM_APP + 31;
pub const TOGGLE_DOCK: u32 = WM_APP + 32;
pub const DOCK_STATUS: u32 = WM_APP + 33;
/// An app began to hear him, or the last one stopped.
pub const LISTENING: u32 = WM_APP + 34;
pub const DOCK_KEY: usize = 74;

pub struct Dock {
    child: Child,
    watcher: Option<(u32, OwnedHandle)>,
    watcher_window: HWND,
    // Wake the backup wait immediately when entering or leaving full screen.
    cadence: Option<Arc<(OwnedHandle, AtomicBool)>>,
    pub trial: u64,
    window: HWND,
    _sound: Option<desk_tools::sound::Sound>,
    last_network: Cell<Option<Network>>,
    pending_audio: Cell<usize>,
}

/// Decision (28 December 2026): only the private build offers a taskbar replacement.
/// An older saved choice is cleared at startup, so it stays off until its 20-second trial and his own click.
pub fn offered() -> bool {
    desk_control::PRIVATE_BUILD && !desk_control::fake::folder()
        .is_some_and(|folder| folder.join("dock-trial-only.txt").exists())
}

// The supervised trial and recovery still need the executable before rollout.
pub fn executable() -> Option<PathBuf> {
    if !desk_control::PRIVATE_BUILD { return None; }
    let exe = std::env::current_exe().ok()?.with_file_name("rocker-dock.exe");
    exe.is_file().then_some(exe)
}

pub fn fixture() -> bool {
    desk_control::fake::folder().is_some_and(|folder| folder.join("dock-fixture.txt").is_file())
}

#[cfg(test)]
pub fn enabled(folder: &Path) -> bool {
    std::fs::read(folder.join("dock.json")).ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| value.get("enabled")?.as_bool()).unwrap_or(false)
}

#[cfg(test)]
pub fn set_enabled(folder: &Path, enabled: bool) -> io::Result<()> {
    set(folder, "enabled", enabled)
}

pub fn set_always(folder: &Path, always: bool) -> io::Result<()> {
    set(folder, "always", always)
}

fn set(folder: &Path, key: &str, on: bool) -> io::Result<()> {
    change(folder, |value| { value.insert(key.into(), on.into()); })
}

type Settings = serde_json::Map<String, serde_json::Value>;
fn change<T>(folder: &Path, update: impl FnOnce(&mut Settings) -> T) -> io::Result<T> {
    std::fs::create_dir_all(folder)?;
    let path = folder.join("dock.json");
    let mut value: serde_json::Map<String, serde_json::Value> = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Default::default(),
        Err(error) => return Err(error),
    };
    let original = value.clone();
    let answer = update(&mut value);
    if value == original { return Ok(answer); }
    let bytes = serde_json::to_vec_pretty(&value)?;
    let next = folder.join(format!("dock-session.{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new().create_new(true).write(true).open(&next)?;
    let wrote = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = wrote.and_then(|_| std::fs::rename(&next, path));
    if result.is_err() { let _ = std::fs::remove_file(next); }
    result.map(|_| answer)
}

// Only a confirmed switch writes taskbar=true. The older enabled bit
// described a second bar and never authorizes hiding the Windows one.
fn flag(p: &Settings, key: &str) -> bool {
    p.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn failed(p: &mut Settings, time: u64) -> bool {
    let repeated = p.get("taskbarCrash").and_then(|v| v.as_u64())
        .is_some_and(|then| time.saturating_sub(then) <= 600);
    p.insert("taskbarCrash".into(), time.into());
    if repeated {
        for key in ["enabled", "taskbar", "taskbarRunning"] { p.insert(key.into(), false.into()); }
    }
    repeated
}

pub fn wanted(folder: &Path) -> bool {
    std::fs::read(folder.join("dock.json")).ok()
        .and_then(|data| serde_json::from_slice::<Settings>(&data).ok())
        .is_some_and(|p| flag(&p, "taskbar") && flag(&p, "taskbarAfterTrial"))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Resume { Off, On, Upgraded, Crashed }

pub fn resume(folder: &Path) -> io::Result<Resume> {
    if !folder.join("dock.json").exists() { return Ok(Resume::Off); }
    let loss = folder.join(wire::TRAY_LOSS);
    let detected = now();
    let lost_at = std::fs::read_to_string(&loss).ok().and_then(|s| s.parse::<u64>().ok())
        .filter(|time| *time <= detected).unwrap_or(detected);
    let resume = change(folder, |p| {
        let old = flag(p, "enabled") && !flag(p, "taskbarAfterTrial");
        if old { p.insert("taskbarUpgradePending".into(), true.into()); }
        let off = if flag(p, "taskbarUpgradePending") { Resume::Upgraded } else { Resume::Off };
        if flag(p, "enabled") { p.insert("enabled".into(), false.into()); }
        if !flag(p, "taskbar") { return off; }
        // Pre-trial builds could already write taskbar=true. Only an
        // explicit, confirmed switch after rollout can opt into resume.
        if !flag(p, "taskbarAfterTrial") {
            p.insert("taskbar".into(), false.into());
            p.insert("taskbarRunning".into(), false.into());
            p.remove("taskbarCrash");
            return off;
        }
        // Clean stops clear this bit. If the watcher also died (such
        // as a power cut) the next start is our first evidence of loss.
        if flag(p, "taskbarRunning") && failed(p, lost_at) { return Resume::Crashed; }
        p.insert("taskbarRunning".into(), true.into());
        Resume::On
    })?;
    let _ = std::fs::remove_file(loss);
    Ok(resume)
}

pub fn upgrade_shown(folder: &Path) -> io::Result<()> {
    change(folder, |p| { p.remove("taskbarUpgradePending"); })
}

pub fn taken(folder: &Path, manual: bool) -> io::Result<()> {
    change(folder, |p| {
        if manual {
            p.remove("taskbarUpgradePending");
            p.insert("taskbarAfterTrial".into(), true.into());
            p.insert("taskbar".into(), true.into());
            p.remove("taskbarCrash");
        }
        p.insert("taskbarRunning".into(), true.into());
        p.insert("enabled".into(), true.into());
    })
}

pub fn lost(folder: &Path) -> io::Result<bool> {
    change(folder, |p| failed(p, now()))
}

pub fn ended(folder: &Path, forget: bool) -> io::Result<()> {
    change(folder, |p| {
        p.insert("enabled".into(), false.into());
        p.insert("taskbarRunning".into(), false.into());
        if forget {
            p.remove("taskbarAfterTrial");
            p.insert("taskbar".into(), false.into());
            p.remove("taskbarCrash");
        }
    })
}

pub fn message() -> u32 {
    let message: Vec<u16> = wire::MESSAGE.encode_utf16().chain([0]).collect();
    unsafe { RegisterWindowMessageW(message.as_ptr()) }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MicState {
    pub mode: &'static str,
    pub app: String,
    pub program: String,
    pub more: usize,
}

impl Default for MicState {
    fn default() -> Self {
        Self { mode: "unknown", app: String::new(), program: String::new(), more: 0 }
    }
}

static MIC: Mutex<Option<MicState>> = Mutex::new(None);
static SOUND: Mutex<Option<(String, bool)>> = Mutex::new(None);

pub fn mic() -> MicState {
    MIC.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

pub fn clear_mic() {
    *MIC.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Whether an app hears him through a microphone now.
static HEARD: AtomicBool = AtomicBool::new(false);

pub fn heard() -> bool {
    HEARD.load(Ordering::Relaxed)
}

/// Tell the tray when that changes, for the lights.
pub fn hears(window: isize, now: Option<&desk_mic::Now>) {
    let heard = now.is_some_and(|now| now.apps.iter().any(|app| now.hears(app) == desk_mic::Hears::Yes));
    if HEARD.swap(heard, Ordering::Relaxed) != heard {
        unsafe { PostMessageW(window as HWND, LISTENING, 0, 0); }
    }
}

fn update_mic(window: isize, now: &desk_mic::Now) {
    hears(window, Some(now));
    let mut state = MicState::default();
    if now.unread != 0 || now.wrong.is_some() || now.mics.iter().any(|mic| mic.muted.is_none()) {
        state.mode = "unknown";
    } else if now.all_muted() && (!now.mics.is_empty() || now.mute_all) {
        state.mode = "muted";
    } else {
        let mut live: Vec<_> = now.apps.iter().filter(|app| now.hears(app) == desk_mic::Hears::Yes).collect();
        live.sort_by_key(|app| std::cmp::Reverse(app.since));
        if let Some(app) = live.first() {
            state = MicState { mode: "live", app: app.name.clone(), program: app.program.clone().unwrap_or_default(), more: live.len() - 1 };
        } else if let Some(words) = now.about_discord() {
            state = MicState { mode: "discord", app: words.into(), ..state };
        } else {
            state.mode = "quiet";
        }
    }
    let mut old = MIC.lock().unwrap_or_else(|e| e.into_inner());
    if old.as_ref() != Some(&state) {
        *old = Some(state);
        drop(old);
        unsafe { PostMessageW(window as HWND, DOCK_STATUS, 1, 0); }
    }
}

pub struct MicObserver {
    pub inner: desk_mic::extras::Joined,
    pub tray: isize,
}

impl desk_mic::screens::Extras for MicObserver {
    fn start(&mut self, handle: desk_mic::screens::Handle) { self.inner.start(handle); }
    fn keys(&self) -> String { self.inner.keys() }
    fn changed(&mut self, before: &desk_mic::Now, now: &desk_mic::Now) {
        self.inner.changed(before, now);
        update_mic(self.tray, now);
    }
    fn switches(&self) -> Vec<desk_mic::screens::Switch> { self.inner.switches() }
    fn flip(&mut self, id: &str) { self.inner.flip(id); }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Network { Wired, Wifi, Disconnected, Unknown }

fn network() -> Network {
    let Some((wired, wifi)) = links() else { return Network::Unknown };
    if wired { Network::Wired } else if wifi { Network::Wifi } else { Network::Disconnected }
}

/// Whether a cable and Wi-Fi are each connected. None when Windows doesn't answer.
pub fn links() -> Option<(bool, bool)> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    let mut wired = false;
    let mut wifi = false;
    // Safety: the Windows table is valid until FreeMibTable. Only its declared row count is read.
    unsafe {
        if GetIfTable2(&mut table) == 0 && !table.is_null() {
            for row in std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize) {
                if row.InterfaceAndOperStatusFlags._bitfield & 0b11 == 0b01 && row.OperStatus == IfOperStatusUp {
                    wired |= row.Type == 6; // IF_TYPE_ETHERNET_CSMACD
                    wifi |= row.Type == 71; // IF_TYPE_IEEE80211
                }
            }
            FreeMibTable(table.cast());
            Some((wired, wifi))
        } else { None }
    }
}

// SendMessageTimeout reports delivery separately from the dock's WM_COPYDATA reply.
fn acknowledged(send: impl FnOnce(&mut usize) -> LRESULT) -> bool {
    let mut reply = 0;
    send(&mut reply) != 0 && reply != 0
}

// 1 and 2 are also the bits for mic and sound. On show or the visible clock tick (3),
// retry each missed channel once, reading its current value instead of keeping old payloads.
fn deliver_audio(pending: &Cell<usize>, which: usize, mut send: impl FnMut(usize) -> bool) {
    let due = match which {
        1 | 2 => which,
        3 => pending.get(),
        _ => return,
    };
    for channel in [1, 2] {
        if due & channel != 0 {
            pending.set(if send(channel) { pending.get() & !channel } else { pending.get() | channel });
        }
    }
}

fn sibling(fake: bool) -> io::Result<PathBuf> {
    let exe = executable().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "rocker-dock.exe is missing beside Rocker"))?;
    if fake {
        #[cfg(feature = "released")]
        return Err(io::ErrorKind::InvalidInput.into());
        #[cfg(not(feature = "released"))]
        if !fixture() || !std::fs::read(&exe)?.windows(b"DESK_DOCK_FIXTURE".len()).any(|bytes| bytes == b"DESK_DOCK_FIXTURE") {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "the dock fixture needs the test sibling"));
        }
    }
    Ok(exe)
}

// Run on a worker, never on the tray message loop. An unresponsive
// shell cannot trap the worker or leave a delayed writer behind.
pub fn restore(home: &Path) -> bool {
    if !home.join(wire::MARKER).exists() && !home.join(OWED).exists() && !orphaned(home) { return true; }
    let Ok(exe) = std::env::current_exe() else { return false };
    let Ok(mut child) = Command::new(exe).arg("--restore-taskbar").arg(home)
        .creation_flags(CREATE_NO_WINDOW).spawn() else { return false };
    if unsafe { WaitForSingleObject(child.as_raw_handle(), 5000) } != WAIT_OBJECT_0 {
        let _ = child.kill();
        return false;
    }
    !home.join(wire::MARKER).exists() && !orphaned(home)
}

pub fn multiple(home: &Path) -> bool {
    taskbar::shell_id(home).is_some_and(taskbar::multiple)
}

// Wait for a job on Start's actual UI loop. Constructing Search alone
// only starts its warm-up thread and can succeed when the UI failed.
pub fn start_ready() -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    desk_search::stage::run(move || { let _ = tx.send(()); }).is_ok()
        && rx.recv_timeout(std::time::Duration::from_secs(2)).is_ok()
}

impl Dock {
    pub fn start(window: HWND, folder: &Path, fake: bool) -> io::Result<Self> {
        let exe = sibling(fake)?;
        let mut command = Command::new(exe);
        command.arg("--data").arg(folder).arg("--host").arg(format!("{}:{}", std::process::id(), window as isize)).creation_flags(CREATE_NO_WINDOW);
        #[cfg(not(feature = "released"))]
        if fake { command.args(["--made-up", "14", "--dark"]); }
        let mut child = command.spawn()?;
        let pid = child.id();
        let tray = window as isize;
        let mut wait = std::ptr::null_mut();
        // Safety: duplicates our child's process handle with only the right to wait, and transfers it to the watcher.
        let duplicated = unsafe { DuplicateHandle(GetCurrentProcess(), child.as_raw_handle(), GetCurrentProcess(), &mut wait, PROCESS_SYNCHRONIZE, 0, 0) };
        if duplicated == 0 {
            let _ = child.kill();
            return Err(io::Error::last_os_error());
        }
        let wait = wait as isize;
        if let Err(error) = thread::Builder::new().name("dock-exit".into()).spawn(move || {
            // Safety: the duplicated handle remains valid until this thread closes it.
            unsafe {
                WaitForSingleObject(wait as HANDLE, INFINITE);
                CloseHandle(wait as HANDLE);
                PostMessageW(tray as HWND, DOCK_EXITED, pid as usize, 0);
            }
        }) {
            unsafe { CloseHandle(wait as HANDLE); }
            let _ = child.kill();
            return Err(error);
        }
        // On stand-ins this is the made-up sound, so a test that quits with the taskbar on ends the same threads he does.
        let log = std::sync::Arc::new(|_: &str| {});
        let sound = Some(desk_tools::sound::Sound::start(log, move |now| {
            let title = now.output.as_ref().and_then(|id| now.outputs.iter().find(|output| &output.id == id))
                .map_or("Sound output unavailable".into(), |output| format!("{}, {:.0}%", output.name, now.volume * 100.0));
            let next = (title, now.muted);
            let mut old = SOUND.lock().unwrap_or_else(|e| e.into_inner());
            if old.as_ref() != Some(&next) {
                *old = Some(next);
                drop(old);
                unsafe { PostMessageW(tray as HWND, DOCK_STATUS, 2, 0); }
            }
        }));
        Ok(Self { child, watcher: None, cadence: None, watcher_window: std::ptr::null_mut(), trial: 0, window: std::ptr::null_mut(), _sound: sound, last_network: Cell::new(None), pending_audio: Cell::new(0) })
    }

    pub fn return_now(&self, tray: HWND) -> bool {
        let Some((pid, _)) = self.watcher.as_ref() else { return false };
        if self.watcher_lost() { return false; }
        let mut who = 0;
        unsafe {
            GetWindowThreadProcessId(self.watcher_window, &mut who);
            who == *pid && PostMessageW(self.watcher_window, wire::SWITCH_OFF, 0, tray as isize) != 0
        }
    }

    pub fn stopped(&self) -> bool {
        unsafe { WaitForSingleObject(self.child.as_raw_handle(), 0) == WAIT_OBJECT_0 }
    }

    pub fn watcher_status(&self) -> Option<u32> {
        let (_, handle) = self.watcher.as_ref()?;
        unsafe {
            let mut code = 1;
            if WaitForSingleObject(handle.as_raw_handle(), 0) != WAIT_OBJECT_0 { return None; }
            GetExitCodeProcess(handle.as_raw_handle(), &mut code);
            Some(code)
        }
    }

    pub fn watcher_lost(&self) -> bool { self.watcher_status().is_some() }

    pub fn returning(&self) -> bool {
        if self.watcher_window.is_null() { return false; }
        let key: Vec<u16> = wire::WAITING.encode_utf16().chain([0]).collect();
        unsafe { !GetPropW(self.watcher_window, key.as_ptr()).is_null() }
    }

    pub fn watching(&self) -> bool { self.watcher.is_some() }

    pub fn confirmed(&self, pid: u32, window: HWND) -> bool {
        self.watcher_window == window && !window.is_null() && self.watcher.as_ref().is_some_and(|pair| pair.0 == pid)
    }

    pub fn accept(&mut self, pid: u32, window: HWND) -> bool {
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(window, &mut owner); }
        if owner != pid || !self.watcher_window.is_null() || !self.watcher.as_ref().is_some_and(|pair| pair.0 == pid) { return false; }
        self.watcher_window = window;
        true
    }

    pub fn guard(&mut self, tray: HWND, home: &Path) -> io::Result<()> {
        if self.watching() { return Ok(()); }
        let pid = self.pid();
        let tray = tray as isize;
        let exe = executable().ok_or(io::ErrorKind::NotFound)?;
        let mut relay = Command::new(&exe).arg("--watch-launcher").arg(home)
            .arg(format!("{}:{tray}", std::process::id()))
            .arg(format!("{pid}:{}", self.window as isize)).arg(self.trial.to_string())
            .creation_flags(CREATE_NO_WINDOW).spawn()?;
        if unsafe { WaitForSingleObject(relay.as_raw_handle(), 2500) } != WAIT_OBJECT_0 {
            let _ = relay.kill();
            return Err(io::ErrorKind::TimedOut.into());
        }
        let id = relay.try_wait()?.and_then(|status| status.code()).filter(|n| *n > 1).ok_or(io::ErrorKind::BrokenPipe)? as u32;
        // No handshake until a wait on the independent process is installed.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE, 0, id) };
        if handle.is_null() { return Err(io::Error::last_os_error()); }
        // Validate the image before retaining any right to terminate it.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        if unsafe { QueryFullProcessImageNameW(handle.as_raw_handle(), 0, path.as_mut_ptr(), &mut len) } == 0
            || Path::new(&String::from_utf16_lossy(&path[..len as usize])) != exe {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let wait = handle.try_clone()?;
        // A second deadline in the tray covers a watcher stuck in an Explorer call.
        let trial = self.trial != 0;
        let trial_limit = self.trial as u32 * 1000 + 6000;
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if event.is_null() { return Err(io::Error::last_os_error()); }
        let cadence = Arc::new((unsafe { OwnedHandle::from_raw_handle(event) }, AtomicBool::new(false)));
        if !trial { self.cadence = Some(cadence.clone()); }
        thread::Builder::new().name("taskbar-rescue".into()).spawn(move || {
            let mut code = 1;
            unsafe {
                let process = wait.as_raw_handle();
                let handles = [process, cadence.0.as_raw_handle()];
                let mut wait_ms = if trial { trial_limit } else { 12000 };
                let mut grace = false;
                loop {
                    let result = WaitForMultipleObjects(2, handles.as_ptr(), 0, wait_ms);
                    if result == WAIT_OBJECT_0 { break; }
                    if result == WAIT_FAILED {
                        // The independent process handle is still valid.
                        if WaitForSingleObject(process, wait_ms) != WAIT_TIMEOUT { break; }
                    }
                    if !trial {
                        let limit = if cadence.1.load(Ordering::Acquire) { 35000 } else { 12000 };
                        if result == WAIT_OBJECT_0 + 1 {
                            wait_ms = limit;
                            grace = false;
                            continue;
                        }
                        let name: Vec<u16> = "Rocker.Taskbar.Watcher".encode_utf16().chain([0]).collect();
                        let mut window = std::ptr::null_mut();
                        let key: Vec<u16> = wire::LOOP_TIME.encode_utf16().chain([0]).collect();
                        let mut age = u32::MAX;
                        loop {
                            window = FindWindowExW(std::ptr::null_mut(), window, name.as_ptr(), std::ptr::null());
                            if window.is_null() { break; }
                            let mut who = 0;
                            GetWindowThreadProcessId(window, &mut who);
                            if who != id { continue; }
                            let last = GetPropW(window, key.as_ptr()) as usize;
                            if last != 0 {
                                let now = windows_sys::Win32::System::SystemInformation::GetTickCount64() as usize;
                                age = now.wrapping_sub(last).min(u32::MAX as usize) as u32;
                            }
                            break;
                        }
                        if age < limit {
                            wait_ms = limit - age;
                            grace = false;
                            continue;
                        }
                        // Opening a laptop may advance the tick count
                        // before the watcher gets its resume message.
                        if !grace {
                            grace = true;
                            wait_ms = 2000;
                            continue;
                        }
                    }
                    TerminateProcess(process, 1);
                    WaitForSingleObject(process, 500);
                    break;
                }
                GetExitCodeProcess(process, &mut code);
                PostMessageW(tray as HWND, wire::WATCH_END, pid as usize, code as isize);
            }
        })?;
        self.watcher = Some((id, handle));
        Ok(())
    }

    pub fn pid(&self) -> u32 { self.child.id() }

    pub fn heard(&mut self, callback: usize, source: HWND) -> bool {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(source, &mut pid); }
        if pid != self.pid() { return false; }
        if matches!(callback, wire::FRAME | wire::DEFER) {
            self.window = source;
        }
        if self.window != source { return false; }
        if matches!(callback, wire::DOCK_VISIBLE | wire::DOCK_HIDDEN | wire::DOCK_FULLSCREEN)
            && let Some(cadence) = &self.cadence {
            let full = callback == wire::DOCK_FULLSCREEN;
            if cadence.1.swap(full, Ordering::AcqRel) != full {
                unsafe { SetEvent(cadence.0.as_raw_handle()); }
            }
        }
        true
    }

    pub fn notify(&self, message: u32, operation: usize, tray: HWND) {
        if !self.window.is_null() && message != 0 {
            unsafe {
                PostMessageW(self.window, message, operation, tray as isize);
                if matches!(operation, wire::APPLY_ALWAYS_ON | wire::APPLY_ALWAYS_OFF) && !self.watcher_window.is_null() {
                    PostMessageW(self.watcher_window, wire::RESERVE, 0, tray as isize);
                }
            }
        }
    }

    pub fn status(&self, tray: HWND, which: usize, fake: bool) {
        if self.window.is_null() { return; }
        deliver_audio(&self.pending_audio, which, |channel| self.send_audio(tray, channel, fake));
        if which == 3 {
            let state = if fake { Network::Wired } else { network() };
            if self.last_network.get() == Some(state) { return; }
            let (kind, title) = match state {
                Network::Wired => ("wired", "Ethernet, connected"),
                Network::Wifi => ("wifi", "Wi-Fi, connected"),
                Network::Disconnected => ("none", "Network disconnected"),
                Network::Unknown => ("none", "Network status unavailable"),
            };
            let accepted = self.send_status(tray, serde_json::json!({"kind":"network","type":kind,"title":title}));
            self.last_network.set(accepted.then_some(state));
        }
    }

    fn send_audio(&self, tray: HWND, which: usize, fake: bool) -> bool {
        let payload = match which {
            1 => {
                let mic = if fake { MicState { mode: "live", app: "Recorder".into(), ..Default::default() } } else { mic() };
                serde_json::json!({"kind":"mic", "mode":mic.mode, "app":mic.app, "program":mic.program, "more":mic.more})
            }
            2 => {
                let (title, muted) = if fake { ("Speakers, 72%".into(), false) } else {
                    SOUND.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(|| ("Sound output unavailable".into(), false))
                };
                serde_json::json!({"kind":"sound","title":title,"muted":muted})
            }
            _ => return false,
        };
        self.send_status(tray, payload)
    }

    fn send_status(&self, tray: HWND, payload: serde_json::Value) -> bool {
        let mut bytes = payload.to_string().into_bytes();
        let data = COPYDATASTRUCT { dwData: wire::STATUS_DATA, cbData: bytes.len() as u32, lpData: bytes.as_mut_ptr().cast() };
        // SAFETY: Windows copies the payload for the call. Both data and reply outlive this bounded send.
        acknowledged(|reply| unsafe {
            SendMessageTimeoutW(self.window, WM_COPYDATA, tray as usize, (&data as *const COPYDATASTRUCT) as isize,
                SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT, 100, reply)
        })
    }

    pub fn sign_out(self) {
        if !self.watcher_window.is_null() {
            unsafe {
                SendMessageTimeoutW(self.watcher_window, WM_ENDSESSION, 1, 0, SMTO_BLOCK | SMTO_ABORTIFHUNG, 500, std::ptr::null_mut());
            }
        }
    }

    pub fn stop(&mut self, message: u32, tray: HWND) {
        // A watcher waiting for Explorer must outlive both a dead
        // dock and a subsequent tray exit. It owns no lock while idle.
        let waiting = self.returning();
        if let Some((id, process)) = self.watcher.take() && !waiting {
            // Windows may have recycled a crashed watcher's window already.
            unsafe {
                let handle = process.as_raw_handle();
                let mut owner = 0;
                GetWindowThreadProcessId(self.watcher_window, &mut owner);
                if owner == id && WaitForSingleObject(handle, 0) == WAIT_TIMEOUT {
                    PostMessageW(self.watcher_window, WM_CLOSE, 0, 0);
                }
                let pending: Vec<u16> = wire::WAITING.encode_utf16().chain([0]).collect();
                if WaitForSingleObject(handle, 2500) == WAIT_TIMEOUT &&
                    GetPropW(self.watcher_window, pending.as_ptr()).is_null() {
                    TerminateProcess(handle, 1);
                    WaitForSingleObject(handle, 500);
                }
            }
        }
        self.notify(message, wire::STOP, tray);
        // Safety: waits on the handle to our own dock, for a bounded time.
        if unsafe { WaitForSingleObject(self.child.as_raw_handle(), 500) } == WAIT_TIMEOUT {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{enabled, set_always, set_enabled};
    use serde_json::{Value, json};
    use std::{fs, path::PathBuf, time::{SystemTime, UNIX_EPOCH}};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let folder = std::env::temp_dir().join(format!("rocker-soldock-{}-{nonce}", std::process::id()));
            fs::create_dir(&folder).unwrap();
            Self(folder)
        }

        fn state(&self) -> Value {
            serde_json::from_slice(&fs::read(self.0.join("dock.json")).unwrap()).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("dock.json"));
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn hosted_settings_preserve_each_other_and_unknown_values() {
        let fixture = Fixture::new();
        assert!(!enabled(&fixture.0));
        set_enabled(&fixture.0, true).unwrap();
        assert_eq!(fixture.state(), json!({ "enabled": true }));
        fs::write(fixture.0.join("dock.json"), r#"{"enabled":true,"future":{"size":2}}"#).unwrap();
        set_always(&fixture.0, true).unwrap();
        assert!(enabled(&fixture.0));
        assert_eq!(fixture.state(), json!({ "enabled": true, "always": true, "future": { "size": 2 } }));
        set_enabled(&fixture.0, false).unwrap();
        assert!(!enabled(&fixture.0));
        assert_eq!(fixture.state(), json!({ "enabled": false, "always": true, "future": { "size": 2 } }));
        set_always(&fixture.0, false).unwrap();
        assert_eq!(fixture.state(), json!({ "enabled": false, "always": false, "future": { "size": 2 } }));
    }

    #[test]
    fn rollout_discards_legacy_opt_in_once_and_keeps_a_new_choice() {
        let fixture = Fixture::new();
        let f = &fixture.0;
        fs::write(f.join("dock.json"), r#"{"taskbar":true,"taskbarRunning":true,"taskbarCrash":123,"enabled":true,"always":true}"#).unwrap();
        assert!(!super::wanted(f));
        assert_eq!(super::resume(f).unwrap(), super::Resume::Upgraded);
        assert_eq!(fixture.state(), json!({"taskbar":false,"taskbarRunning":false,"enabled":false,"always":true,"taskbarUpgradePending":true}));
        assert_eq!(super::resume(f).unwrap(), super::Resume::Upgraded);
        super::upgrade_shown(f).unwrap();
        assert_eq!(super::resume(f).unwrap(), super::Resume::Off);
        super::taken(f, true).unwrap();
        super::ended(f, false).unwrap();
        assert!(super::wanted(f));
        assert_eq!(super::resume(f).unwrap(), super::Resume::On);
        assert_eq!(fixture.state()["always"], true);
    }

    #[test]
    fn only_confirmed_choice_survives_clean_stops_and_two_losses_turn_it_off() {
        let fixture = Fixture::new();
        let f = &fixture.0;
        set_enabled(f, true).unwrap();
        assert_eq!(super::resume(f).unwrap(), super::Resume::Upgraded);
        super::taken(f, true).unwrap();
        super::ended(f, false).unwrap();
        assert_eq!(super::resume(f).unwrap(), super::Resume::On);
        assert_eq!(super::resume(f).unwrap(), super::Resume::On);
        assert_eq!(super::resume(f).unwrap(), super::Resume::Crashed);
        assert_eq!(fixture.state()["taskbar"], false);
        super::taken(f, true).unwrap();
        super::ended(f, true).unwrap();
        assert_eq!(super::resume(f).unwrap(), super::Resume::Off);
    }

    #[test]
    fn separate_tray_crashes_are_timed_when_they_happen() {
        let fixture = Fixture::new();
        let f = &fixture.0;
        super::taken(f, true).unwrap();
        let loss = f.join(super::wire::TRAY_LOSS);
        fs::write(&loss, "1000").unwrap();
        assert_eq!(super::resume(f).unwrap(), super::Resume::On);
        fs::write(&loss, "1601").unwrap();
        assert_eq!(super::resume(f).unwrap(), super::Resume::On);
        fs::write(&loss, "2201").unwrap();
        assert_eq!(super::resume(f).unwrap(), super::Resume::Crashed);
        assert!(!loss.exists());
    }

    #[test]
    fn unreadable_settings_stay_unchanged() {
        let fixture = Fixture::new();
        let path = fixture.0.join("dock.json");
        let damaged = b"{\"enabled\":true,";
        fs::write(&path, damaged).unwrap();
        assert!(!enabled(&fixture.0));
        assert!(set_always(&fixture.0, true).is_err());
        assert!(set_enabled(&fixture.0, false).is_err());
        assert_eq!(fs::read(path).unwrap().as_slice(), damaged.as_slice());
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
    }
}

#[cfg(test)]
mod delivery_tests {
    use super::*;

    #[test]
    fn status_needs_both_delivery_and_acceptance() {
        assert!(!acknowledged(|_| 1));
        assert!(!acknowledged(|reply| { *reply = 1; 0 }));
        assert!(acknowledged(|reply| { *reply = 1; 1 }));
    }

    #[test]
    fn refresh_retries_each_missed_channel_once_with_its_latest_value() {
        let pending = Cell::new(0);
        let mut seen = Vec::new();
        for channel in [1, 2] {
            deliver_audio(&pending, channel, |id| { seen.push((id, "old")); false });
        }
        deliver_audio(&pending, 3, |id| { seen.push((id, "new")); id == 1 });
        assert_eq!(seen, [(1, "old"), (2, "old"), (1, "new"), (2, "new")]);
        deliver_audio(&pending, 3, |id| { seen.push((id, "latest")); true });
        assert_eq!(&seen[4..], [(2, "latest")]);
        deliver_audio(&pending, 3, |_| panic!("resent accepted status"));
        deliver_audio(&pending, 1, |_| false);
        deliver_audio(&pending, 1, |_| true);
        deliver_audio(&pending, 3, |_| panic!("resent superseded status"));
    }
}
