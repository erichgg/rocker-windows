//! Shell handover policy. The watcher owns the saved shell state and applies these orders.
//! Both message-loop readiness and an independently reachable recovery path are required.

/// Also how often the watcher looks at Windows' taskbar. Two are never to show for over 3 seconds, and with a look every 3 it was
/// 3.002 when Explorer came back without telling anybody.
pub const PING: std::time::Duration = std::time::Duration::from_millis(2500);
pub const FULLSCREEN_PING_SECONDS: u64 = 30;
pub const CRASH_WINDOW_SECONDS: u64 = 10 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    UseDock,
    UseWindows,
    WatcherReady,
    DockFrame,
    StartReady,
    SavedShellState,
    Tick,
    Timeout(u64),
    Pong(u64),
    DockExited,
    WatcherLost,
    TrayLost,
    ExplorerStarted,
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    SaveShellState,
    HideTaskbar,
    RestoreTaskbar,
    Ping(u64),
    StartDock,
    StopDock,
    ReplaceFrozenDock,
}

#[derive(Default, Debug)]
pub struct Recovery {
    requested: bool,
    watcher: bool,
    dock: bool,
    start: bool,
    saved: bool,
    hidden: bool,
    ping: Option<u64>,
    sequence: u64,
    missed: u8,
    last_crash: Option<u64>,
    shutting_down: bool,
}

impl Recovery {
    pub fn hidden(&self) -> bool {
        self.hidden
    }

    fn restore(&mut self, orders: &mut Vec<Order>) {
        if std::mem::take(&mut self.hidden) {
            orders.push(Order::RestoreTaskbar);
        }
        self.saved = false;
        self.ping = None;
        self.missed = 0;
    }

    fn crashed(&mut self, now: u64, hung: bool, orders: &mut Vec<Order>) {
        self.restore(orders);
        self.dock = false;
        self.start = false;
        if !self.requested {
            return;
        }
        let repeated = self.last_crash.replace(now).is_some_and(|last| now.saturating_sub(last) <= CRASH_WINDOW_SECONDS);
        if repeated {
            self.requested = false;
            if hung {
                orders.push(Order::StopDock);
            }
        } else {
            orders.push(if hung { Order::ReplaceFrozenDock } else { Order::StartDock });
        }
    }

    /// `now` is monotonic seconds. Tick is scheduled only while the shell is hidden.
    pub fn on(&mut self, event: Event, now: u64) -> Vec<Order> {
        use Event::*;
        let mut orders = Vec::new();
        if self.shutting_down {
            return orders;
        }
        match event {
            UseDock if !self.requested => {
                self.requested = true;
                self.last_crash = None;
                if !self.dock {
                    orders.push(Order::StartDock);
                }
            }
            UseWindows | WatcherLost | TrayLost => {
                self.requested = false;
                self.restore(&mut orders);
                if std::mem::take(&mut self.dock) {
                    orders.push(Order::StopDock);
                }
                self.start = false;
                if event == WatcherLost {
                    self.watcher = false;
                }
            }
            WatcherReady => self.watcher = true,
            DockFrame => self.dock = true,
            StartReady => self.start = true,
            SavedShellState if self.requested && self.watcher && self.dock && self.start => {
                self.saved = true;
                if !std::mem::replace(&mut self.hidden, true) {
                    orders.push(Order::HideTaskbar);
                }
            }
            Tick if self.hidden => {
                if self.ping.is_some() {
                    self.missed += 1;
                }
                if self.missed >= 3 {
                    self.crashed(now, true, &mut orders);
                } else {
                    self.sequence = self.sequence.wrapping_add(1);
                    let sequence = *self.ping.get_or_insert(self.sequence);
                    orders.push(Order::Ping(sequence));
                }
            }
            Timeout(sequence) if self.ping == Some(sequence) => {
                self.ping = None;
                self.missed += 1;
                if self.missed >= 3 { self.crashed(now, true, &mut orders); }
            }
            Pong(sequence) if self.ping == Some(sequence) => {
                self.missed = 0;
                self.ping = None;
            }
            DockExited => self.crashed(now, false, &mut orders),
            ExplorerStarted if self.hidden => orders.push(Order::HideTaskbar),
            Shutdown => self.shutting_down = true,
            _ => {}
        }
        if self.requested && self.watcher && self.dock && self.start && !self.saved {
            orders.push(Order::SaveShellState);
        }
        orders
    }
}

#[cfg(test)]
mod tests {
    use super::{Event::*, Order::*, *};

    fn healthy() -> Recovery {
        let mut watcher = Recovery::default();
        assert_eq!(watcher.on(UseDock, 0), [StartDock]);
        assert!(watcher.on(DockFrame, 1).is_empty());
        assert!(watcher.on(StartReady, 2).is_empty());
        assert_eq!(watcher.on(WatcherReady, 3), [SaveShellState]);
        assert_eq!(watcher.on(SavedShellState, 4), [HideTaskbar]);
        watcher
    }

    #[test]
    fn no_hide_without_watcher_start_dock_and_saved_state() {
        let mut w = Recovery::default();
        for event in [UseDock, WatcherReady, SavedShellState, DockFrame, SavedShellState] {
            assert!(!w.on(event, 0).contains(&HideTaskbar));
            assert!(!w.hidden());
        }
        assert_eq!(w.on(StartReady, 0), [SaveShellState]);
        assert_eq!(w.on(SavedShellState, 0), [HideTaskbar]);
    }

    #[test]
    fn user_exit_and_either_owner_failure_restore_before_stopping() {
        for event in [UseWindows, TrayLost, WatcherLost] {
            let mut w = healthy();
            assert_eq!(w.on(event, 5), [RestoreTaskbar, StopDock]);
            assert!(!w.hidden());
            assert!(w.on(DockExited, 6).is_empty());
            assert!(w.on(Tick, 36).is_empty());
        }
    }

    #[test]
    fn three_misses_restore_then_replace_and_second_crash_stays_with_windows() {
        let mut w = healthy();
        assert_eq!(w.on(Tick, 34), [Ping(1)]);
        assert_eq!(w.on(Tick, 64), [Ping(1)]);
        assert!(w.on(Pong(0), 70).is_empty());
        assert_eq!(w.on(Tick, 91), [Ping(1)]);
        assert_eq!(w.on(Tick, 94), [RestoreTaskbar, ReplaceFrozenDock]);
        assert!(w.on(DockFrame, 95).is_empty());
        assert_eq!(w.on(StartReady, 95), [SaveShellState]);
        assert_eq!(w.on(SavedShellState, 96), [HideTaskbar]);
        assert_eq!(w.on(DockExited, 101), [RestoreTaskbar]);
        assert!(w.on(ExplorerStarted, 102).is_empty());
        assert_eq!(w.on(UseDock, 103), [StartDock]);
    }

    #[test]
    fn only_three_consecutive_timeouts_replace_the_dock() {
        let mut w = healthy();
        assert_eq!(w.on(Tick, 34), [Ping(1)]);
        assert!(w.on(Timeout(1), 34).is_empty());
        assert_eq!(w.on(Tick, 64), [Ping(2)]);
        assert!(w.on(Timeout(2), 67).is_empty());
        assert_eq!(w.on(Tick, 67), [Ping(3)]);
        assert!(w.on(Pong(3), 68).is_empty());
        for seq in 4..=6 {
            assert_eq!(w.on(Tick, 70 + seq * 3), [Ping(seq)]);
            let orders = w.on(Timeout(seq), 73 + seq * 3);
            if seq < 6 { assert!(orders.is_empty()); }
            else { assert_eq!(orders, [RestoreTaskbar, ReplaceFrozenDock]); }
        }
    }

    #[test]
    fn pong_rearms_heartbeat_and_shutdown_leaves_windows_to_explorer() {
        let mut w = healthy();
        assert_eq!(w.on(ExplorerStarted, 5), [HideTaskbar]);
        assert_eq!(w.on(Tick, 34), [Ping(1)]);
        w.on(Pong(1), 35);
        assert_eq!(w.on(Tick, 64), [Ping(2)]);
        w.on(Shutdown, 65);
        assert!(w.on(DockExited, 66).is_empty());
    }
}
