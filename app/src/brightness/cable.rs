//! The two ways to the monitors: the real one, which is Windows' monitor calls, and the made-up one that tests use.

use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use windows_sys::Win32::Devices::Display::*;
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::core::{BOOL, s, w};

use super::{Cable, Found};

/// The real monitors, or made-up ones when a test runs. With a test's folder set, the real ones are never made, so nothing can
/// reach them.
pub fn pick() -> Arc<dyn Cable> {
    match desk_control::fake::folder() {
        Some(folder) => Arc::new(MadeUp(folder.to_path_buf())),
        None => Arc::new(Real),
    }
}

// ---- The real ones ----

/// Its number for brightness, in the standard every monitor with a cable setting follows.
const BRIGHTNESS: u8 = 0x10;

struct Real;

/// Windows' monitor calls. They're loaded when a screen is first asked, because Rocker's tray never needs them.
struct Calls {
    count: unsafe extern "system" fn(HMONITOR, *mut u32) -> BOOL,
    open: unsafe extern "system" fn(HMONITOR, u32, *mut PHYSICAL_MONITOR) -> BOOL,
    close: unsafe extern "system" fn(u32, *const PHYSICAL_MONITOR) -> BOOL,
    get: unsafe extern "system" fn(HANDLE, u8, *mut MC_VCP_CODE_TYPE, *mut u32, *mut u32) -> i32,
    set: unsafe extern "system" fn(HANDLE, u8, u32) -> i32,
}

fn calls() -> Option<&'static Calls> {
    static CALLS: OnceLock<Option<Calls>> = OnceLock::new();
    CALLS.get_or_init(|| {
        // SAFETY: it's Windows' own library, from its own folder, and it's never let go. Each type is the one in windows-sys for
        // that name.
        unsafe {
            let library = LoadLibraryExW(w!("dxva2.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if library.is_null() { return None; }
            Some(Calls {
                count: std::mem::transmute::<unsafe extern "system" fn() -> isize, _>(GetProcAddress(library, s!("GetNumberOfPhysicalMonitorsFromHMONITOR"))?),
                open: std::mem::transmute::<unsafe extern "system" fn() -> isize, _>(GetProcAddress(library, s!("GetPhysicalMonitorsFromHMONITOR"))?),
                close: std::mem::transmute::<unsafe extern "system" fn() -> isize, _>(GetProcAddress(library, s!("DestroyPhysicalMonitors"))?),
                get: std::mem::transmute::<unsafe extern "system" fn() -> isize, _>(GetProcAddress(library, s!("GetVCPFeatureAndVCPFeatureReply"))?),
                set: std::mem::transmute::<unsafe extern "system" fn() -> isize, _>(GetProcAddress(library, s!("SetVCPFeature"))?),
            })
        }
    }).as_ref()
}

fn text(wide: &[u16]) -> String {
    String::from_utf16_lossy(&wide[..wide.iter().position(|c| *c == 0).unwrap_or(wide.len())])
}

/// Every part of the desktop, with Windows' short name for it, such as \\.\DISPLAY1.
fn desktops() -> Vec<(HMONITOR, String, MONITORINFO)> {
    unsafe extern "system" fn one(monitor: HMONITOR, _: HDC, _: *mut RECT, to: LPARAM) -> BOOL {
        // SAFETY: `to` is the list below, which outlives the call that runs this.
        let list = unsafe { &mut *(to as *mut Vec<(HMONITOR, String, MONITORINFO)>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: the size says it's the longer of the two kinds, and that's what it is.
        if unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) } != 0 {
            list.push((monitor, text(&info.szDevice), info.monitorInfo));
        }
        1
    }
    let mut list = Vec::new();
    // SAFETY: Windows calls `one` before this returns, and never after.
    unsafe { EnumDisplayMonitors(null_mut(), null(), Some(one), &raw mut list as LPARAM) };
    list
}

/// The monitors that are on: the part of the desktop each one shows, its path, and its own name.
fn plugged(require_all: bool) -> Option<Vec<(String, String, String)>> {
    let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = Vec::new();
    let mut found = false;
    // It can change between the two questions.
    for _ in 0..4 {
        let (mut p, mut m) = (0u32, 0u32);
        // SAFETY: the two lists are as long as the numbers say, and Windows writes how many it used.
        let said = unsafe {
            if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut p, &mut m) != 0 { return None; }
            paths = vec![DISPLAYCONFIG_PATH_INFO::default(); p as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); m as usize];
            QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut p, paths.as_mut_ptr(), &mut m, modes.as_mut_ptr(), null_mut())
        };
        paths.truncate(p as usize);
        match said {
            0 => { found = true; break; }
            ERROR_INSUFFICIENT_BUFFER => continue,
            _ => return None,
        }
    }
    if !found { return None; }
    let mut all = Vec::new();
    for path in paths {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        source.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: path.sourceInfo.adapterId,
            id: path.sourceInfo.id,
        };
        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        target.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        };
        // SAFETY: each one begins with its header, which says what it is and how long.
        let both = unsafe { DisplayConfigGetDeviceInfo((&raw mut source).cast()) == 0 && DisplayConfigGetDeviceInfo((&raw mut target).cast()) == 0 };
        let id = text(&target.monitorDevicePath);
        if both && !id.is_empty() {
            all.push((text(&source.viewGdiDeviceName), id, text(&target.monitorFriendlyDeviceName)));
        } else if require_all {
            // An unknown target could be mirroring the one we would blank.
            return None;
        }
    }
    Some(all)
}

impl Real {
    /// Opens the monitor that has this path now, for one question. It's looked up each time, so after a change of screens nothing
    /// can go to whichever monitor took its place.
    fn with<T>(&self, id: &str, ask: impl FnOnce(&Calls, HANDLE) -> Option<T>) -> Option<T> {
        let calls = calls()?;
        let plugged = plugged(false)?;
        let part = &plugged.iter().find(|p| p.1 == id)?.0;
        // Two monitors showing the same thing share one part of the desktop, and Windows doesn't say which handle is whose.
        if plugged.iter().filter(|p| p.0 == *part).count() != 1 { return None; }
        let monitor = desktops().into_iter().find(|d| d.1 == *part)?.0;
        let mut one = [PHYSICAL_MONITOR::default()];
        let mut many = 0;
        // SAFETY: there's room for one, and only one is asked for. The handle is closed below, whatever the answer was.
        unsafe {
            if (calls.count)(monitor, &mut many) == 0 || many != 1 || (calls.open)(monitor, 1, one.as_mut_ptr()) == 0 { return None; }
            let said = ask(calls, one[0].hPhysicalMonitor);
            (calls.close)(1, one.as_ptr());
            said
        }
    }
}

impl Real {
    fn active(require_all: bool) -> Option<Vec<Found>> {
        let desktops = desktops();
        let paths = plugged(require_all)?;
        let count = paths.len();
        let active: Vec<_> = paths.into_iter().filter_map(|(part, id, name)| {
            let info = desktops.iter().find(|d| d.1 == part)?.2;
            let r = info.rcMonitor;
            // MONITORINFOF_PRIMARY is 1.
            let main = info.dwFlags & 1 != 0;
            let name = if name.trim().is_empty() { "Screen".into() } else { name.trim().into() };
            Some(Found { id, name, main, at: [r.left, r.top, r.right, r.bottom] })
        }).collect();
        (!require_all || count == active.len()).then_some(active)
    }
}

/// Read only the Windows desktop map. No physical monitor handles or DDC calls.
pub fn active() -> Option<Vec<Found>> {
    match desk_control::fake::folder() {
        Some(folder) => MadeUp(folder).list(),
        None => Real::active(true),
    }
}

impl Cable for Real {
    fn list(&self) -> Option<Vec<Found>> { Real::active(false) }

    fn read(&self, id: &str) -> Option<(u32, u32)> {
        self.with(id, |calls, monitor| {
            let (mut now, mut most) = (0, 0);
            // SAFETY: the handle is open, and it writes only the two numbers.
            (unsafe { (calls.get)(monitor, BRIGHTNESS, null_mut(), &mut now, &mut most) } != 0).then_some((now, most))
        })
    }

    fn write(&self, id: &str, level: u32) -> bool {
        // SAFETY: the handle is open.
        self.with(id, |calls, monitor| Some(unsafe { (calls.set)(monitor, BRIGHTNESS, level) } != 0)) == Some(true)
    }
}

// ---- The made-up ones ----

/// Monitors from screens.txt in the test's folder, one on a line: id | name | level | highest | left,top,right,bottom | how.
/// The first is the main one. `how` is any of "refuses", "silent", and "slow 800" for how many milliseconds each answer takes.
/// A test unplugs one by taking its line out. Every level that was sent is added to screens-sent.txt.
struct MadeUp(PathBuf);

/// Two screens can be asked at once, and they share the file.
static FILE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn file() -> std::sync::MutexGuard<'static, ()> { FILE.lock().unwrap_or_else(|e| e.into_inner()) }

struct Line { found: Found, now: u32, most: u32, how: String }

impl MadeUp {
    fn lines(&self) -> Vec<Line> {
        let says = std::fs::read_to_string(self.0.join("screens.txt"))
            .unwrap_or_else(|_| "main | Studio 27 | 30 | 100 | 0,0,2560,1440 |\nedge | Desk Strip | 95 | 100 | 2560,0,5120,720 |".into());
        says.lines().filter_map(|line| {
            let p: Vec<&str> = line.split('|').map(str::trim).collect();
            let at: Vec<i32> = p.get(4)?.split(',').filter_map(|n| n.trim().parse().ok()).collect();
            let found = Found { id: p[0].into(), name: p[1].into(), main: false, at: at.try_into().ok()? };
            Some(Line { found, now: p[2].parse().ok()?, most: p[3].parse().ok()?, how: p.get(5).unwrap_or(&"").to_string() })
        }).enumerate().map(|(i, mut l)| { l.found.main = i == 0; l }).collect()
    }

    fn one(&self, id: &str) -> Option<Line> {
        let one = { let _file = file(); self.lines().into_iter().find(|l| l.found.id == id)? };
        let mut words = one.how.split_whitespace();
        if words.any(|w| w == "slow") {
            std::thread::sleep(Duration::from_millis(words.next().and_then(|n| n.parse().ok()).unwrap_or(500)));
        }
        (!one.how.contains("silent")).then_some(one)
    }
}

impl Cable for MadeUp {
    fn list(&self) -> Option<Vec<Found>> {
        let _file = file();
        Some(self.lines().into_iter().map(|l| l.found).collect())
    }

    fn read(&self, id: &str) -> Option<(u32, u32)> {
        self.one(id).map(|l| (l.now, l.most))
    }

    fn write(&self, id: &str, level: u32) -> bool {
        let Some(one) = self.one(id).filter(|l| !l.how.contains("refuses")) else { return false };
        let _file = file();
        let lines: Vec<String> = self.lines().iter().map(|l| {
            let [a, b, c, d] = l.found.at;
            let now = if l.found.id == one.found.id { level } else { l.now };
            format!("{} | {} | {now} | {} | {a},{b},{c},{d} | {}", l.found.id, l.found.name, l.most, l.how)
        }).collect();
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(self.0.join("screens-sent.txt")) {
            let _ = writeln!(f, "{id} {level}");
        }
        std::fs::write(self.0.join("screens.txt"), lines.join("\n")).is_ok()
    }
}

#[cfg(test)]
pub fn made_up(folder: PathBuf) -> Arc<dyn Cable> { Arc::new(MadeUp(folder)) }

/// What Windows lists, for a check that asks no monitor anything.
#[cfg(test)]
pub fn listed() -> Option<Vec<Found>> { Real.list() }
