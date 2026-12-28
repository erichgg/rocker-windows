//! Same-session notifications between Rocker's tray window and its dock, using plain Win32 message parameters.

pub const MESSAGE: &str = "Rocker.Dock.Host.1";

// Dock to tray.
pub const START: usize = 1;
pub const MIC: usize = 2;
pub const VOLUME: usize = 3;
pub const USE_WINDOWS: usize = 4;
pub const FRAME: usize = 5;
pub const DOCK_VISIBLE: usize = 6;
pub const DOCK_HIDDEN: usize = 7;
pub const DOCK_FULLSCREEN: usize = 8;
pub const ALWAYS_ON: usize = 9;
pub const ALWAYS_OFF: usize = 10;
pub const REFRESH_NETWORK: usize = 17;

// Tray to dock.
pub const START_OPENED: usize = 11;
pub const START_CLOSED: usize = 12;
pub const STOP: usize = 13;
pub const THEME: usize = 14;
pub const APPLY_ALWAYS_ON: usize = 15;
pub const APPLY_ALWAYS_OFF: usize = 16;
pub const STATUS_DATA: usize = 0x5244_5301;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Host {
    pub pid: u32,
    pub window: isize,
}

impl Host {
    pub fn parse(text: &str) -> Option<Self> {
        let (pid, window) = text.split_once(':')?;
        let (pid, window) = (pid.parse().ok()?, window.parse().ok()?);
        (pid != 0 && window != 0).then_some(Self { pid, window })
    }
}
