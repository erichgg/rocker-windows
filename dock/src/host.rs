//! Same-session notifications between Rocker's tray window and its dock, using plain Win32 message parameters.

pub const MESSAGE: &str = "Rocker.Dock.Host.1";

// Dock to tray.
pub const START: usize = 1;
pub const MIC: usize = 2;
pub const VOLUME: usize = 3;
pub const SOUND_DOWN: usize = 22;
pub const LOUDER: usize = 23;
pub const QUIETER: usize = 24;
pub const USE_WINDOWS: usize = 4;
pub const FRAME: usize = 5;
pub const DEFER: usize = 18;
pub const RUNNING_NOW: usize = 19;
pub const STORAGE: usize = 26;
pub const INSTALLED_APPS: usize = 27;
pub const SETTINGS: usize = 28;
pub const TRAY_LOSS: &str = "taskbar-tray-loss.txt";

// The watcher confirms that both owners are responding before taking the bar.
pub const WATCH_READY: u32 = 0x8000 + 84;
pub const WATCH_END: u32 = 0x8000 + 85;
pub const TRAY_PING: u32 = 0x8000 + 105;
pub const TRAY_PONG: u32 = 0x8000 + 106;
pub const DOCK_PONG: u32 = 0x8000 + 107;
pub const TRAY_HUNG: u32 = 47;
pub const RETRY_TIMER: usize = 108;
pub const LOOP_TIME: &str = "Rocker.Watcher.LastLoop";
pub const PING: u32 = 0x8000 + 86;
pub const CHECK_BAR: u32 = 0x8000 + 111;
pub const ARMED: u32 = 0x8000 + 109;
pub const HANDOVER: u32 = 0x8000 + 87;
pub const RETURN: u32 = 0x8000 + 88;
pub const TAKEN: u32 = 0x8000 + 96;
pub const REHIDDEN: u32 = 0x8000 + 91;
pub const TRIAL: u32 = 0x8000 + 89;
pub const RETRY: u32 = 43;
pub const FULL_SCREEN: u32 = 45;
pub const RESHOW_LIMIT: u32 = 46;
pub const RESTORED: u32 = 0x8000 + 103;
pub const RESERVE: u32 = 0x8000 + 104;
pub const SWITCH_OFF: u32 = 0x8000 + 101;
pub const RETURN_FAILED: u32 = 0x8000 + 102;
pub const CHOSEN_WINDOWS: u32 = 44;
pub const SHOW_RETURN_ERROR: usize = 20;
pub const SHOW_SAVE_ERROR: usize = 21;
pub const SHOW_VISIBILITY_ERROR: usize = 22;
pub const WAITING: &str = "Rocker.WaitingForExplorer";
pub const PEEK: u32 = 0x8000 + 99;
pub const END_PEEK: u32 = 0x8000 + 100;
pub const GAME_LEFT: u32 = 0x8000 + 110;
pub const PEEK_FAILED: u32 = 0x8000 + 108;
pub const MARKER: &str = "taskbar-before-dock.txt";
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
pub const UNLOCKED: usize = 29;
pub const QUICK_ICONS: usize = 30;
pub const PINS_CHANGED: usize = 31;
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
