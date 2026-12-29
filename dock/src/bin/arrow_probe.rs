//! Developer tool only. Never shipped or run by the walkthrough.
#[path = "../overflow.rs"]
mod overflow;
use std::{
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Command, ExitCode},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::Threading::*,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};

struct Original {
    bar: HWND,
    pid: u32,
    at: RECT,
    region: HRGN,
    has_region: bool,
}

impl Original {
    fn capture() -> Result<Self, String> {
        unsafe {
            if FindWindowW(w!("Rocker.Taskbar.Watcher"), None).is_ok() {
                return Err("Rocker's watcher would re-hide the bar. Select Windows' taskbar before probing.".into());
            }
            let bar = FindWindowW(w!("Shell_TrayWnd"), None).map_err(|e| e.to_string())?;
            let pid = overflow::owner(bar);
            if pid == 0
                || pid != overflow::owner(GetShellWindow())
                || !IsWindowVisible(bar).as_bool()
                || overflow::list(pid).is_some()
                || IsHungAppWindow(bar).as_bool()
            {
                return Err(
                    "Need a responsive visible Windows bar with its icon list closed".into(),
                );
            }
            let mut at = RECT::default();
            GetWindowRect(bar, &mut at).map_err(|e| e.to_string())?;
            let region = CreateRectRgn(0, 0, 0, 0);
            if region.is_invalid() {
                return Err("cannot save original region".into());
            }
            let has_region = GetWindowRgn(bar, region).0 != 0;
            Ok(Self {
                bar,
                pid,
                at,
                region,
                has_region,
            })
        }
    }

    fn same(&self) -> bool {
        overflow::owner(self.bar) == self.pid
            && unsafe { overflow::owner(GetShellWindow()) == self.pid }
    }

    fn restore(&self) -> bool {
        if !self.same() {
            return false;
        }
        if let Some(h) = overflow::list(self.pid) {
            overflow::close(h, self.pid);
        }
        unsafe {
            let r = self.at;
            let _ = SetWindowPos(
                self.bar,
                None,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
            );
            let copy = CreateRectRgn(0, 0, 0, 0);
            if copy.is_invalid() {
                return false;
            }
            let ok = if self.has_region {
                CombineRgn(Some(copy), Some(self.region), None, RGN_COPY).0 != 0
                    && SetWindowRgn(self.bar, Some(copy), true) != 0
            } else {
                SetWindowRgn(self.bar, None, true) != 0
            };
            if !self.has_region || !ok {
                let _ = DeleteObject(copy.into());
            }
            let mut now = RECT::default();
            let test = CreateRectRgn(0, 0, 0, 0);
            let same_region = (GetWindowRgn(self.bar, test).0 != 0) == self.has_region
                && (!self.has_region || EqualRgn(test, self.region).as_bool());
            let _ = DeleteObject(test.into());
            ok && same_region
                && IsWindowVisible(self.bar).as_bool()
                && GetWindowRect(self.bar, &mut now).is_ok()
                && now == r
        }
    }

    fn probe(&self) -> Result<(), String> {
        unsafe {
            let empty = CreateRectRgn(0, 0, 0, 0);
            if empty.is_invalid() {
                return Err("cannot make empty region".into());
            }
            if SetWindowRgn(self.bar, Some(empty), true) == 0 {
                let _ = DeleteObject(empty.into());
                return Err("Explorer rejected the clip".into());
            }
            let _ = ShowWindow(self.bar, SW_SHOWNOACTIVATE);
            if GetWindowRgnBox(self.bar, &mut RECT::default()) != NULLREGION {
                return Err("Explorer removed clip".into());
            }
            let result = overflow::press(self.bar, self.pid);
            println!(
                "bar_rehidden_before_probe_hide={}",
                !IsWindowVisible(self.bar).as_bool()
            );
            let list = result?;
            let mut r = RECT::default();
            GetWindowRect(list, &mut r).map_err(|e| e.to_string())?;
            println!(
                "opened=true bounds={},{},{},{}",
                r.left, r.top, r.right, r.bottom
            );
            if !self.same() {
                return Err("Explorer changed".into());
            }
            let _ = ShowWindow(self.bar, SW_HIDE);
            std::thread::sleep(Duration::from_millis(350));
            println!(
                "bar_hidden={} list_stayed={}",
                !IsWindowVisible(self.bar).as_bool(),
                overflow::list(self.pid) == Some(list)
            );
            Ok(())
        }
    }
}

impl Drop for Original {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.region.into());
        }
    }
}

fn run() -> Result<(), String> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mode = std::env::args().nth(1).unwrap_or_default();
    if mode != "--probe" && mode != "--worker" {
        return Err("Run arrow_probe.exe --probe only with the owner present.".into());
    }
    let original = Original::capture()?;
    if mode == "--worker" {
        if std::env::args().nth(2) != Some(original.pid.to_string()) {
            return Err("shell changed".into());
        }
        let outcome = original.probe();
        if !original.restore() {
            return Err("worker could not confirm restoration".into());
        }
        return outcome;
    }
    // Each process saves the pre-probe state before the worker changes
    // anything. Either can return it if the other exits unexpectedly.
    let mut worker = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .args(["--worker", &original.pid.to_string()])
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|e| e.to_string())?;
    let completed =
        unsafe { WaitForSingleObject(HANDLE(worker.as_raw_handle()), 3400) } == WAIT_OBJECT_0;
    if !completed {
        let _ = worker.kill();
    }
    let result = worker.wait();
    let restored = original.restore();
    println!("restored={restored} timed_out={}", !completed);
    if restored && completed && result.is_ok_and(|s| s.success()) {
        Ok(())
    } else {
        Err("probe incomplete".into())
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
