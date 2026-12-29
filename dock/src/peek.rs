//! Explorer opens its own icon list. Listen for dismissal
//! only during the loan. Mouse clicks still go to their real targets.
use crate::overflow;
use windows::Win32::Graphics::Gdi::{GetWindowRgnBox, NULLREGION};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT},
    UI::{
        Input::{KeyboardAndMouse::*, *},
        WindowsAndMessaging::*,
    },
};

const ESCAPE: i32 = 73;
const AWAY: Duration = Duration::from_secs(10);

pub struct Peek {
    target: HWND,
    fake: bool,
    inside: bool,
    deadline: Instant,
    list: Option<(HWND, u32)>,
    arrow: Option<(i32, i32)>,
}

impl Peek {
    fn listen(target: HWND, fake: bool, bar: HWND) -> Option<Self> {
        if fake {
            if !unsafe { GetPropW(bar, windows::core::w!("Rocker.Fake.PeekBlocked")) }.is_invalid() {
                return None;
            }
        } else if crate::run::game_in_front() {
            return None;
        }
        let watch = Self {
            target, fake, inside: false, deadline: Instant::now() + AWAY, list: None, arrow: None,
        };
        if !fake {
            unsafe {
                // Escape is a hotkey, so Rocker never receives other keys.
                // Mouse presses still reach their normal targets.
                RegisterHotKey(Some(target), ESCAPE, MOD_NOREPEAT, VK_ESCAPE.0 as u32).ok()?;
                let mouse = RAWINPUTDEVICE {
                    usUsagePage: 1,
                    usUsage: 2,
                    dwFlags: RIDEV_INPUTSINK,
                    hwndTarget: target,
                };
                RegisterRawInputDevices(&[mouse], size_of::<RAWINPUTDEVICE>() as u32).ok()?;
            }
        }
        Some(watch)
    }

    pub fn open(target: HWND, fake: bool, bar: HWND, packed: usize, dock_ready: &dyn Fn() -> bool) -> Result<Self, String> {
        let mut watch = Self::listen(target, fake, bar).ok_or("dismissal unavailable or full screen")?;
        let (x, y) = (packed as i32, (packed >> 32) as i32);
        let pid = overflow::owner(bar);
        watch.arrow = Some((x, y));
        unsafe {
            if pid == 0 || GetWindowRgnBox(bar, &mut RECT::default()) != NULLREGION {
                return Err("taskbar has no empty clip".into());
            }
            let _ = ShowWindow(bar, SW_SHOWNOACTIVATE);
            if GetWindowRgnBox(bar, &mut RECT::default()) != NULLREGION {
                return Err("Explorer removed the clip".into());
            }
            let list = if fake {
                match GetPropW(bar, windows::core::w!("Rocker.Fake.ArrowFailure")).0 as usize {
                    1 => return Err("no chevron".into()),
                    2 => {
                        let (_sender, receiver) = std::sync::mpsc::channel::<()>();
                        let _ = receiver.recv_timeout(Duration::from_millis(1250));
                        return Err("UI Automation timed out".into());
                    }
                    3 => return Err("no visible Explorer list".into()),
                    _ => {}
                }
                let list = HWND(GetPropW(bar, windows::core::w!("Rocker.Fake.Overflow")).0);
                if list.is_invalid() || overflow::owner(list) != pid { return Err("missing stand-in list".into()); }
                let _ = ShowWindow(list, SW_SHOWNOACTIVATE);
                list
            } else {
                overflow::press(bar, pid)?
            };
            watch.list = Some((list, pid));
            if overflow::owner(bar) != pid { return Err("Explorer restarted during Invoke".into()); }
            // Still clipped to nothing, the bar is no use to him, so a slow
            // dock can't cost him the list he just opened.
            if GetWindowRgnBox(bar, &mut RECT::default()) != NULLREGION && !dock_ready() {
                return Err("dock stopped answering".into());
            }
            let _ = ShowWindow(bar, SW_HIDE);
            if IsWindowVisible(bar).as_bool() || GetWindowRgnBox(bar, &mut RECT::default()) != NULLREGION {
                return Err("could not re-hide taskbar".into());
            }
            if !fake && crate::run::game_in_front() { return Err("full screen began".into()); }
            let mut rect = RECT::default();
            GetWindowRect(list, &mut rect).map_err(|e| format!("list bounds: {e}"))?;
            let screen = crate::run::main_screen();
            let gap = (8.0 * crate::run::main_scale()).round() as i32;
            let width = rect.right - rect.left;
            let height = rect.bottom - rect.top;
            let left = (x - width/2).min(screen.right() - width - gap).max(screen.x);
            let top = (y - height - gap).max(screen.y);
            SetWindowPos(list, Some(HWND_TOPMOST), left, top, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE)
                .map_err(|e| format!("place list: {e}"))?;
            if !IsWindowVisible(list).as_bool() { return Err("list closed while opening".into()); }
            GetWindowRect(list, &mut rect).map_err(|e| format!("check list bounds: {e}"))?;
            if (rect.left - left).abs() > 2 || (rect.top - top).abs() > 2 {
                return Err("Explorer did not accept the list position".into());
            }
        }
        Ok(watch)
    }

    pub fn fallback(target: HWND, fake: bool, bar: HWND) -> Option<Self> {
        let mut watch = Self::listen(target, fake, bar)?;
        let mut r = RECT::default();
        unsafe {
            GetWindowRect(bar, &mut r).ok()?;
            let screen = crate::run::main_screen();
            // Leave Explorer in auto-hide. Changing that setting just for
            // this press would resize every maximized application.
            SetWindowPos(
                bar,
                Some(HWND_TOPMOST),
                r.left,
                screen.bottom() - (r.bottom - r.top),
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOSIZE,
            )
            .ok()?;
            if !IsWindowVisible(bar).as_bool() { return None; }
            watch.inside = !fake && Self::over_bar(bar);
            watch.deadline = Instant::now() + AWAY;
            Some(watch)
        }
    }

    // The deadline is part of the existing message wait, only while
    // Explorer is on loan. Its auto-hide can move it off a still pointer.
    pub fn remaining(&mut self, bar: HWND) -> Duration {
        if let Some((list, pid)) = self.list {
            return if overflow::list(pid) == Some(list) { Duration::from_secs(60) } else { Duration::ZERO };
        }
        let now = Instant::now();
        if now >= self.deadline && !self.fake && Self::over_bar(bar) {
            self.deadline = now + AWAY;
            self.inside = true;
        }
        self.deadline.saturating_duration_since(now)
    }

    fn over_bar(bar: HWND) -> bool {
        let mut pt = POINT::default();
        unsafe { GetCursorPos(&mut pt).is_ok() && Self::inside(bar, pt) }
    }

    fn inside(bar: HWND, pt: POINT) -> bool {
        let root = unsafe { GetAncestor(WindowFromPoint(pt), GA_ROOT) };
        root == bar || matches!(
            crate::watch::class_of(root.0 as isize).as_str(),
            "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland" | "#32768"
        )
    }

    pub fn dismiss(&mut self, message: u32, key: usize, value: LPARAM, bar: HWND) -> bool {
        if message == WM_HOTKEY {
            return key == ESCAPE as usize;
        }
        if self.fake {
            // Private desktop fixture sends a simulated outside click
            // directly here. No registration or real pointer is involved.
            return message == WM_LBUTTONDOWN;
        }
        if message != WM_INPUT {
            return false;
        }
        unsafe {
            let mut raw = RAWINPUT::default();
            let mut size = size_of::<RAWINPUT>() as u32;
            if GetRawInputData(
                HRAWINPUT(value.0 as _),
                RID_INPUT,
                Some((&raw mut raw).cast()),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            ) == u32::MAX
                || raw.header.dwType != RIM_TYPEMOUSE.0
            {
                return false;
            }
            let buttons = RI_MOUSE_LEFT_BUTTON_DOWN
                | RI_MOUSE_RIGHT_BUTTON_DOWN
                | RI_MOUSE_MIDDLE_BUTTON_DOWN;
            // The dock receives the release on its own arrow. Let that
            // message toggle the list once, without reopening on release.
            let mut pt = POINT::default();
            let arrow = self.arrow.is_some_and(|(x,y)| {
                let scale = crate::run::main_scale();
                GetCursorPos(&mut pt).is_ok() && (pt.x-x).abs() <= (16.0*scale) as i32
                    && pt.y >= y && pt.y < y + ((crate::scene::GAP + crate::scene::HIGH)*scale) as i32
            });
            let inside = arrow || Self::over_bar(bar);
            if inside != self.inside {
                self.inside = inside;
                self.deadline = Instant::now() + AWAY;
            }
            !inside && raw.data.mouse.Anonymous.Anonymous.usButtonFlags as u32 & buttons != 0
        }
    }
}
impl Drop for Peek {
    fn drop(&mut self) {
        if let Some((h, pid)) = self.list.take() { overflow::close(h, pid); }
        if !self.fake {
            unsafe {
                let mouse = RAWINPUTDEVICE {
                    usUsagePage: 1,
                    usUsage: 2,
                    dwFlags: RIDEV_REMOVE,
                    hwndTarget: HWND::default(),
                };
                let _ = RegisterRawInputDevices(&[mouse], size_of::<RAWINPUTDEVICE>() as u32);
                let _ = UnregisterHotKey(Some(self.target), ESCAPE);
            }
        }
    }
}
