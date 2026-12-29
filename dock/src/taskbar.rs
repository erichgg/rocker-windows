//! The watcher is the only writer during a handover. A second copy can recover
//! after its death, but must first acquire the same per-session lock.
use std::{fs, io::Write, path::Path, time::{Duration, Instant}};
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::Threading::*,
    UI::{Accessibility::*, Shell::*, WindowsAndMessaging::*},
};
use windows::core::{PCWSTR, w};

#[path = "taskbar_shape.rs"]
mod shape;

pub const OWED: &str = "taskbar-auto-hide-owed.txt";

fn setting(bytes: &[u8]) -> Option<usize> {
    std::str::from_utf8(bytes.split(|&b| b == b'\n').next()?).ok()?
        .trim().parse().ok().filter(|n| *n <= 3)
}

fn owed(marker: &Path) -> Option<usize> {
    fs::read(marker.with_file_name(OWED)).ok().and_then(|bytes| setting(&bytes))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub fn shell_id(_home: &Path) -> Option<u32> {
    #[cfg(feature = "released")]
    {
        Some(0)
    }
    #[cfg(not(feature = "released"))]
    {
        if std::env::var_os("DESK_CONTROL_FAKE").as_deref() != Some(_home.as_os_str())
            || !_home.join("dock-fixture.txt").is_file()
        {
            return None;
        }
        std::env::var("ROCKER_FAKE_SHELL")
            .ok()?
            .parse::<u32>()
            .ok()
            .filter(|p| *p != 0)
    }
}

fn actual_explorer(pid: u32) -> bool {
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut path = [0u16; 1024];
        let mut n = path.len() as u32;
        let found = QueryFullProcessImageNameW(
            p,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(path.as_mut_ptr()),
            &mut n,
        )
        .is_ok();
        let _ = CloseHandle(p);
        found
            && String::from_utf16_lossy(&path[..n as usize])
                .to_lowercase()
                .ends_with(r"\explorer.exe")
    }
}

fn tray_class(win: HWND) -> bool {
    let mut name = [0u16; 32];
    let len = unsafe { GetClassNameW(win, &mut name) };
    String::from_utf16_lossy(&name[..len.max(0) as usize]) == "Shell_TrayWnd"
}

pub fn multiple(fake: u32) -> bool {
    unsafe {
        if fake != 0 {
            return explorer_tray(fake)
                .is_some_and(|(w, _)| !GetPropW(w, w!("Rocker.Fake.Secondary")).is_invalid());
        }
        // The new monitor can arrive before Explorer builds its second bar.
        if GetSystemMetrics(SM_CMONITORS) > 1 { return true; }
        let pid = owner(GetShellWindow());
        let mut after = None;
        while let Ok(win) = FindWindowExW(None, after, w!("Shell_SecondaryTrayWnd"), PCWSTR::null())
        {
            if owner(win) == pid && IsWindowVisible(win).as_bool() {
                return true;
            }
            after = Some(win);
        }
        false
    }
}

pub fn owner(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut pid));
    }
    pid
}

// A new take always moves a newly created file into place. Its file
// index distinguishes even identical bytes and preserved timestamps.
// Metadata-only access still works when another handle denies reads.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Marker(u32, u32, u32);

impl Marker {
    pub fn read(path: &Path) -> Option<Self> {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
        let file = fs::OpenOptions::new().access_mode(0).open(path).ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
        Some(Self(info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow))
    }

    // Only a different file proves that another owner has taken over.
    // Deletion tells us nothing about the window on the screen.
    pub fn superseded(self, path: &Path) -> bool {
        Self::read(path).is_some_and(|id| id != self)
    }
}

// Called only by the hidden recovery command in either executable.
// The caller can time out even if a shell extension stalls in Windows.
pub fn rescue(home: &Path) -> bool {
    rescue_for(home, None, 2000, &|| ())
}

fn visible_bar(win: HWND) -> bool {
    unsafe { IsWindowVisible(win).as_bool() && GetWindowRgnBox(win, &mut RECT::default()) != NULLREGION }
}

// Only Rocker's combination of SW_HIDE and an empty region warrants
// intervention without a record. Leave an ordinary auto-hidden bar alone.
fn hidden_and_clipped(win: HWND) -> bool {
    unsafe { !IsWindowVisible(win).as_bool() && GetWindowRgnBox(win, &mut RECT::default()) == NULLREGION }
}

pub fn orphaned(home: &Path) -> bool {
    shell_id(home).and_then(explorer_tray).is_some_and(|(win, _)| hidden_and_clipped(win))
}

pub fn windows_ready(home: &Path) -> bool {
    let Some(fake) = shell_id(home) else { return false };
    let path = home.join("taskbar-before-dock.txt");
    let shell = Shell::new(&path, fake);
    shell.bar().is_some_and(|win| shell.returned(win, 180))
}

/// `up` runs as soon as Windows' taskbar is back and answers, so Rocker's
/// can go. The setting and the record come after it: a slow disk, or a
/// program holding the record open, is no reason to leave two showing.
pub fn rescue_for(home: &Path, expected: Option<Marker>, millis: u32, up: &dyn Fn()) -> bool {
    let path = home.join("taskbar-before-dock.txt");
    // The new owner may already hold the lock. Retire promptly in
    // that case, then check again under the lock before touching Explorer.
    let retired = || expected.is_some_and(|id| id.superseded(&path));
    if retired() { return true; }
    let Some(fake) = shell_id(home) else {
        return false;
    };
    let Some(_lock) = Lock::take(fake) else {
        return false;
    };
    retired() || Shell::new(&path, fake).restore(millis, up)
}

pub struct Lock(HANDLE);
impl Lock {
    pub fn take(fake: u32) -> Option<Self> {
        let name = wide(&format!("Local\\Rocker.Taskbar.{fake}"));
        unsafe {
            let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr())).ok()?;
            if matches!(
                WaitForSingleObject(handle, 0),
                WAIT_OBJECT_0 | WAIT_ABANDONED
            ) {
                return Some(Self(handle));
            }
            let _ = CloseHandle(handle);
            None
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

fn save(path: &Path, bits: &str) -> bool {
    // An interrupted write must never become the original state.
    let tmp = path.with_extension(format!("{}.new", std::process::id()));
    let Ok(mut file) = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
    else {
        return false;
    };
    // A stand-in for a slow disk, on practice folders only.
    #[cfg(not(feature = "released"))]
    while path.with_file_name("dock-fixture.txt").is_file() && path.with_file_name("hold-record.txt").is_file() {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let synced = writeln!(file, "{bits}")
        .and_then(|_| file.sync_all())
        .is_ok();
    drop(file);
    // MoveFile never replaces an existing destination.
    let ok = synced
        && unsafe {
            windows::Win32::Storage::FileSystem::MoveFileW(
                PCWSTR(wide(&tmp.to_string_lossy()).as_ptr()),
                PCWSTR(wide(&path.to_string_lossy()).as_ptr()),
            )
            .is_ok()
        };
    if !ok {
        let _ = fs::remove_file(tmp);
    }
    ok
}

pub fn shutting_down() -> bool {
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

thread_local! {
    static TARGET: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}
pub const SHOW: u32 = WM_APP + 84;
unsafe extern "system" fn shown(
    _: HWINEVENTHOOK,
    _: u32,
    window: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if child == 0
        && object == OBJID_WINDOW.0
        && !window.is_invalid()
        && TARGET.get() != 0
        && tray_class(window)
    {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(TARGET.get() as _)),
                SHOW,
                WPARAM(window.0 as usize),
                LPARAM(0),
            );
        }
    }
}

// The only lookup for the taskbar, including crash restoration. When
// the icon host joins, delegate the real branch to tray_host::explorer_tray.
pub(crate) fn explorer_tray(fake: u32) -> Option<(HWND, u32)> {
    unsafe {
        let expected = if fake != 0 {
            fake
        } else {
            owner(GetShellWindow())
        };
        if expected == 0 {
            return None;
        }
        if fake == 0 && !actual_explorer(expected) {
            return None;
        }
        let mut after = None;
        loop {
            let win = FindWindowExW(None, after, w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
            if owner(win) == expected {
                return Some((win, expected));
            }
            after = Some(win);
        }
    }
}

pub struct Shell<'a> {
    marker: &'a Path,
    fake: u32,
    hook: HWINEVENTHOOK,
    pid: u32,
    process: HANDLE,
    window: HWND,
    pub shows: usize,
}

impl<'a> Shell<'a> {
    pub fn new(marker: &'a Path, fake: u32) -> Self {
        Self {
            marker,
            fake,
            hook: Default::default(),
            pid: 0,
            process: HANDLE::default(),
            window: HWND::default(),
            shows: 0,
        }
    }
    fn bar(&self) -> Option<HWND> {
        explorer_tray(self.fake).map(|(window, _)| window)
    }
    pub fn unclip(&self) -> bool {
        self.unchanged()
            && self.answers(self.window, 180)
            && fs::read_to_string(self.marker).is_ok_and(|text| shape::put(self.window, &text))
    }
    pub fn current(&self) -> HWND {
        self.window
    }
    pub fn process(&self) -> HANDLE { self.process }
    pub fn armed(&self) -> bool { self.pid != 0 }
    pub fn missing(&self) -> bool { self.bar().is_none() }

    pub fn showing(&self) -> bool {
        unsafe { IsWindowVisible(self.window).as_bool() || GetWindowRgnBox(self.window, &mut RECT::default()) != NULLREGION }
    }

    pub fn unchanged(&self) -> bool {
        self.bar()
            .is_some_and(|w| w == self.window && owner(w) == self.pid)
    }
    fn state(&self, win: HWND, set: Option<usize>) -> usize {
        if self.fake != 0 {
            // This property lives on the stand-in alone. No app bar calls.
            unsafe {
                if let Some(bits) = set && GetPropW(win, w!("Rocker.Fake.SettingBusy")).is_invalid() {
                    let _ = SetPropW(win, w!("Rocker.Fake.State"), Some(HANDLE((bits + 1) as _)));
                }
                return (GetPropW(win, w!("Rocker.Fake.State")).0 as usize).saturating_sub(1);
            }
        }
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: win,
            ..Default::default()
        };
        unsafe {
            if let Some(bits) = set {
                data.lParam = LPARAM(bits as isize);
                super::bar::send(ABM_SETSTATE, &mut data);
            }
            super::bar::send(ABM_GETSTATE, &mut data)
        }
    }
    // Keep both observations for the trial. Explorer may still be
    // reporting the temporary value from an earlier handover.
    pub fn ready(&self) -> bool {
        self.unchanged() && !multiple(self.fake) && self.answers(self.window, 180)
    }

    pub fn save(&self) -> Option<(bool, bool)> {
        let win = self.bar().filter(|&w| self.answers(w, 180) && !multiple(self.fake))?;
        let before = self.state(win, None);
        // Rocker only ever turns auto-hide on. Once Windows has it off
        // again an old, unconfirmed return has no claim on this take.
        let original = match owed(self.marker) {
            Some(bits) if before & 1 != 0 => bits,
            Some(_) => {
                fs::remove_file(self.marker.with_file_name(OWED)).ok()?;
                before
            }
            None => before,
        };
        let value = shape::capture(win, original)?;
        save(self.marker, &value).then_some((before & 1 != 0, original & 1 != 0))
    }

    pub fn auto_hide(&self) -> Option<bool> {
        let win = self.bar().filter(|&w| self.answers(w, 180))?;
        Some(self.state(win, None) & 1 != 0)
    }

    fn answers(&self, win: HWND, millis: u32) -> bool {
        unsafe {
            if self.fake != 0 && !GetPropW(win, w!("Rocker.Fake.Busy")).is_invalid() {
                return false;
            }
            SendMessageTimeoutW(
                win,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                millis,
                None,
            )
            .0 != 0
        }
    }

    pub fn arm(&mut self, target: HWND) -> bool {
        let Some(win) = self.bar() else { return false };
        let pid = owner(win);
        if pid == 0 {
            return false;
        }
        self.window = win;
        if self.pid == pid {
            return true;
        }
        self.disarm();
        // The process wait is an early wake, never a condition for the
        // handover. The window hook and regular look work without it.
        self.process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.unwrap_or_default();
        TARGET.set(target.0 as isize);
        self.hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_SHOW,
                EVENT_OBJECT_SHOW,
                None,
                Some(shown),
                pid,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if self.hook.is_invalid() {
            return false;
        }
        self.pid = pid;
        true
    }
    pub fn disarm(&mut self) {
        TARGET.set(0);
        if !self.process.is_invalid() {
            unsafe { let _ = CloseHandle(self.process); }
            self.process = HANDLE::default();
        }
        if !self.hook.is_invalid() {
            unsafe {
                let _ = UnhookWinEvent(self.hook);
            }
        }
        self.pid = 0;
        self.hook = Default::default();
    }
    pub fn hide(&mut self, event: Option<HWND>, dock_ready: &dyn Fn() -> bool) -> bool {
        let start = std::time::Instant::now();
        loop {
            if self.ready() {
                if event.is_some_and(|w| w != self.window || !unsafe { IsWindowVisible(w) }.as_bool()) {
                    return true;
                }
                if !dock_ready() { return false; }
                if self.hide_once(event, dock_ready) {
                    return true;
                }
            }
            if start.elapsed().as_millis() >= 950 || !self.unchanged() || shutting_down() {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    fn hide_once(&mut self, event: Option<HWND>, dock_ready: &dyn Fn() -> bool) -> bool {
        let win = self.window;
        if !self.unchanged() || shutting_down() { return false; }
        if event.is_some() {
            self.shows += 1;
        } else {
            let state = self.state(win, None);
            if state & 1 == 0 && self.state(win, Some(state | 1)) & 1 == 0 {
                return false;
            }
            // The shell calls above can stall or even replace this window.
            if !dock_ready() || !self.unchanged() { return false; }
        }
        unsafe {
            // A queued hide could arrive after restore. Hide synchronously,
            // then transfer the region to Windows only after it accepts it.
            if IsWindowVisible(win).as_bool() {
                let _ = ShowWindow(win, SW_HIDE);
            }
            if IsWindowVisible(win).as_bool() {
                return false;
            }
            if GetWindowRgnBox(win, &mut RECT::default()) != NULLREGION {
                let region = CreateRectRgn(0, 0, 0, 0);
                if region.is_invalid() {
                    return false;
                }
                if SetWindowRgn(win, Some(region), false) == 0 {
                    let _ = DeleteObject(region.into());
                    return false;
                }
            }
            GetWindowRgnBox(win, &mut RECT::default()) == NULLREGION
        }
    }
    fn confirm_setting(&self, win: HWND, bits: usize) -> bool {
        // Explorer gets a full second for the setting after answering.
        let until = Instant::now() + Duration::from_secs(1);
        loop {
            if self.bar() != Some(win) { return false; }
            if self.state(win, Some(bits)) & 1 == bits & 1 { return true; }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() { return false; }
            std::thread::sleep(left.min(Duration::from_millis(100)));
        }
    }

    fn returned(&self, win: HWND, millis: u32) -> bool {
        visible_bar(win) && self.answers(win, millis) && self.bar() == Some(win) && visible_bar(win)
    }

    pub fn restore(&mut self, millis: u32, up: &dyn Fn()) -> bool {
        self.disarm();
        let pending = self.marker.with_file_name(OWED);
        let mut bytes = match fs::read(self.marker) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let Some(win) = self.bar() else { return false };
                // With his setting still owed, a hidden bar without its clip
                // is Rocker's doing as well.
                if hidden_and_clipped(win) || !visible_bar(win) && owed(self.marker).is_some() {
                    if !self.answers(win, millis) || self.bar() != Some(win) { return false; }
                    shape::restore(win, "");
                    unsafe { let _ = ShowWindow(win, SW_SHOWNOACTIVATE); }
                    shape::restore(win, "");
                }
                if !self.returned(win, millis) { return false; }
                up();
                // Without an original, don't guess at his auto-hide choice.
                let Some(bits) = owed(self.marker) else { return true };
                let confirmed = self.state(win, None) & 1 == 0 || self.confirm_setting(win, bits);
                if self.bar() != Some(win) || !visible_bar(win) { return false; }
                return confirmed && fs::remove_file(pending).is_ok();
            }
            Err(_) => None,
        };
        let Some(win) = self.bar() else { return false };
        if !visible_bar(win) {
            if !self.answers(win, millis) || self.bar() != Some(win) { return false; }
            let text = String::from_utf8_lossy(bytes.as_deref().unwrap_or_default());
            shape::restore(win, &text);
            unsafe { let _ = ShowWindow(win, SW_SHOWNOACTIVATE); }
            shape::restore(win, &text);
        }
        if !self.returned(win, millis) { return false; }
        up();
        // Give back the screen first. A short sharing violation should
        // cost neither the original setting nor the original shape.
        if bytes.is_none() {
            for _ in 0..4 {
                std::thread::sleep(Duration::from_millis(100));
                if let Ok(saved) = fs::read(self.marker) {
                    if self.bar() != Some(win) { return false; }
                    shape::restore(win, &String::from_utf8_lossy(&saved));
                    bytes = Some(saved);
                    break;
                }
            }
        }
        let earlier = owed(self.marker);
        let bits = earlier.or_else(|| bytes.as_deref().and_then(setting)).unwrap_or_default();
        // Even a marker can contain the old debt copied at save time.
        // Don't apply either record over a newer choice in Windows.
        let confirmed = (earlier.is_some() && self.state(win, None) & 1 == 0)
            || self.confirm_setting(win, bits);
        if self.bar() != Some(win) || !visible_bar(win) { return false; }
        if confirmed {
            if earlier.is_some() { let _ = fs::remove_file(&pending); }
        } else {
            if let Ok(mut log) = fs::OpenOptions::new().create(true).append(true)
                .open(self.marker.with_file_name("desk.log"))
            {
                let _ = writeln!(log, "Windows showed its taskbar but didn’t confirm its auto-hide setting.");
            }
            // Never discard the only original. If writing a second file
            // fails, move the existing record intact without overwriting.
            if earlier.is_none() && !save(&pending, &bits.to_string()) {
                return unsafe {
                    windows::Win32::Storage::FileSystem::MoveFileW(
                        PCWSTR(wide(&self.marker.to_string_lossy()).as_ptr()),
                        PCWSTR(wide(&pending.to_string_lossy()).as_ptr()),
                    ).is_ok()
                };
            }
        }
        fs::remove_file(self.marker).is_ok()
    }
}
impl Drop for Shell<'_> {
    fn drop(&mut self) {
        self.disarm()
    }
}

#[test]
fn never_replace_original() {
    let p = std::env::temp_dir().join(format!("rocker-state-{}", std::process::id()));
    assert!(save(&p, "2"));
    assert!(!save(&p, "3"));
    assert_eq!(fs::read_to_string(&p).unwrap().trim(), "2");
    fs::remove_file(p).unwrap();
}
