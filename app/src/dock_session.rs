//! Tray-side owner of the optional dock. Explorer keeps its taskbar during this stage.

use std::cell::Cell;
use std::io::{self, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::thread;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[allow(dead_code)]
#[path = "../../dock/src/host.rs"]
pub mod wire;

pub const DOCK_EXITED: u32 = WM_APP + 30;
pub const START_VISIBILITY: u32 = WM_APP + 31;
pub const TOGGLE_DOCK: u32 = WM_APP + 32;
pub const DOCK_STATUS: u32 = WM_APP + 33;
pub const DOCK_KEY: usize = 74;

pub struct Dock {
    child: Child,
    window: HWND,
    _sound: Option<desk_tools::sound::Sound>,
    last_network: Cell<Option<Network>>,
    pending_audio: Cell<usize>,
}

pub fn executable() -> Option<PathBuf> {
    if !desk_control::PRIVATE_BUILD { return None; }
    let exe = std::env::current_exe().ok()?.with_file_name("rocker-dock.exe");
    exe.is_file().then_some(exe)
}

pub fn fixture() -> bool {
    desk_control::fake::folder().is_some_and(|folder| folder.join("dock-fixture.txt").is_file())
}

pub fn enabled(folder: &Path) -> bool {
    std::fs::read(folder.join("dock.json")).ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| value.get("enabled")?.as_bool()).unwrap_or(false)
}

pub fn set_enabled(folder: &Path, enabled: bool) -> io::Result<()> {
    set(folder, "enabled", enabled)
}

pub fn set_always(folder: &Path, always: bool) -> io::Result<()> {
    set(folder, "always", always)
}

fn set(folder: &Path, key: &str, on: bool) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let path = folder.join("dock.json");
    let mut value: serde_json::Map<String, serde_json::Value> = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Default::default(),
        Err(error) => return Err(error),
    };
    value.insert(key.into(), on.into());
    let bytes = serde_json::to_vec_pretty(&value)?;
    let next = folder.join(format!("dock-session.{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new().create_new(true).write(true).open(&next)?;
    let wrote = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = wrote.and_then(|_| std::fs::rename(&next, path));
    if result.is_err() { let _ = std::fs::remove_file(next); }
    result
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

fn update_mic(window: isize, now: &desk_mic::Now) {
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
    use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    let mut wired = false;
    let mut wifi = false;
    // Safety: the Windows table is valid until FreeMibTable. Only its declared row count is read.
    let read = unsafe {
        if GetIfTable2(&mut table) == 0 && !table.is_null() {
            for row in std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize) {
                if row.InterfaceAndOperStatusFlags._bitfield & 0b11 == 0b01 && row.OperStatus == IfOperStatusUp {
                    wired |= row.Type == 6; // IF_TYPE_ETHERNET_CSMACD
                    wifi |= row.Type == 71; // IF_TYPE_IEEE80211
                }
            }
            FreeMibTable(table.cast());
            true
        } else { false }
    };
    if wired { Network::Wired } else if wifi { Network::Wifi }
        else if read { Network::Disconnected } else { Network::Unknown }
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

impl Dock {
    pub fn start(window: HWND, folder: &Path, fake: bool) -> io::Result<Self> {
        let exe = executable().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "rocker-dock.exe is missing beside Rocker"))?;
        #[cfg(not(feature = "released"))]
        if fake && !std::fs::read(&exe)?.windows(b"DESK_DOCK_FIXTURE".len()).any(|bytes| bytes == b"DESK_DOCK_FIXTURE") {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "the dock fixture needs the test sibling"));
        }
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
        let sound = if fake { None } else {
            let log = std::sync::Arc::new(|_: &str| {});
            Some(desk_tools::sound::Sound::start(log, move |now| {
                let title = now.output.as_ref().and_then(|id| now.outputs.iter().find(|output| &output.id == id))
                    .map_or("Sound output unavailable".into(), |output| format!("{}, {:.0}%", output.name, now.volume * 100.0));
                let next = (title, now.muted);
                let mut old = SOUND.lock().unwrap_or_else(|e| e.into_inner());
                if old.as_ref() != Some(&next) {
                    *old = Some(next);
                    drop(old);
                    unsafe { PostMessageW(tray as HWND, DOCK_STATUS, 2, 0); }
                }
            }))
        };
        Ok(Self { child, window: std::ptr::null_mut(), _sound: sound, last_network: Cell::new(None), pending_audio: Cell::new(0) })
    }

    pub fn pid(&self) -> u32 { self.child.id() }

    pub fn heard(&mut self, callback: usize, source: HWND) -> bool {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(source, &mut pid); }
        if pid != self.pid() { return false; }
        if callback == wire::FRAME {
            self.window = source;
        }
        self.window == source
    }

    pub fn notify(&self, message: u32, operation: usize, tray: HWND) {
        if !self.window.is_null() && message != 0 {
            unsafe { PostMessageW(self.window, message, operation, tray as isize); }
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

    pub fn stop(&mut self, message: u32, tray: HWND) {
        self.notify(message, wire::STOP, tray);
        // Safety: waits on the handle to our own dock, for a bounded time.
        if unsafe { WaitForSingleObject(self.child.as_raw_handle(), 500) } == WAIT_TIMEOUT {
            let _ = self.child.kill();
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
