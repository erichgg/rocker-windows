//! A short-lived launcher exits before the watcher is allowed to take
//! anything. Ending the tray's process tree then leaves the watcher alive.
use crate::{
    host::{self, Host},
    recovery::{Event, Order, PING, Recovery},
    taskbar::{self, Lock, Shell},
};
use std::{
    cell::Cell,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
use windows::{
    Win32::{Foundation::*, System::Threading::*, UI::WindowsAndMessaging::*},
    core::{PWSTR, w},
};

#[cfg(feature = "released")]
pub fn real_tray(h: Host) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let expected = exe
        .with_file_name("rocker.exe")
        .to_string_lossy()
        .to_lowercase();
    taskbar::owner(window(h)) == h.pid
        && crate::watch::class_of(h.window) == "desk-control-main-tray"
        && crate::watch::process(h.pid).0 == expected
}

fn window(h: Host) -> HWND {
    HWND(h.window as _)
}
fn ask(h: Host, msg: u32, value: usize, from: HWND) -> bool {
    ask_within(h, msg, value, from, 500)
}
fn ask_within(h: Host, msg: u32, value: usize, from: HWND, millis: u32) -> bool {
    let mut reply = 0;
    unsafe {
        taskbar::owner(window(h)) == h.pid
            && SendMessageTimeoutW(
                window(h),
                msg,
                WPARAM(value),
                LPARAM(from.0 as isize),
                SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                millis,
                Some(&mut reply),
            )
            .0 != 0
            && reply == 1
    }
}
fn dock_process(h: Host) -> Option<HANDLE> {
    let mut path = [0u16; 32768];
    let mut size = path.len() as u32;
    unsafe {
        let process = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
            false,
            h.pid,
        )
        .ok()?;
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut size,
        )
        .ok()?;
        (Path::new(&String::from_utf16_lossy(&path[..size as usize]))
            == std::env::current_exe().ok()?)
        .then_some(process)
    }
}

thread_local! {
    static ENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SIGNING_OUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
const CHANGE: u32 = WM_APP + 90;
unsafe extern "system" fn proc(w: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_QUERYENDSESSION => ENDING.set(true),
            WM_ENDSESSION if a.0 == 0 => ENDING.set(false),
            WM_ENDSESSION if a.0 != 0 => {
                SIGNING_OUT.set(true);
                PostQuitMessage(1);
                return LRESULT(0);
            }
            WM_POWERBROADCAST if !crate::run::resumed(a.0) => {}
            WM_DISPLAYCHANGE | WM_POWERBROADCAST => {
                let _ = PostMessageW(Some(w), CHANGE, WPARAM(0), LPARAM(0));
            }
            WM_CLOSE => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(w, m, a, b)
    }
}

// Stamp progress here, never in the window procedure. A sent
// message can reach that procedure inside a stalled Explorer call.
fn stamp(window: HWND) {
    unsafe {
        let tick = windows::Win32::System::SystemInformation::GetTickCount64() as usize;
        let _ = SetPropW(window, windows::core::PCWSTR(crate::wide(host::LOOP_TIME).as_ptr()),
            Some(HANDLE(tick.max(1) as _)));
    }
}

fn return_failed(tray: Host, watcher: HWND) {
    if taskbar::owner(window(tray)) == tray.pid {
        unsafe {
            let _ = PostMessageW(Some(window(tray)), host::RETURN_FAILED,
                WPARAM(std::process::id() as usize), LPARAM(watcher.0 as isize));
        }
    }
}

// Release the ownership lock between attempts. A restarted tray or
// installer can then restore the same marker while this watcher waits.
fn wait_for_shell(home: &Path, created: u32, watcher: HWND, tray: Host, marker: taskbar::Marker, gone: &Cell<bool>, up: &dyn Fn()) -> bool {
    let attempt = || taskbar::rescue_for(home, Some(marker), 2000, up);
    let start = Instant::now();
    let mut next = Duration::ZERO;
    loop {
        stamp(watcher);
        let elapsed = start.elapsed();
        if SIGNING_OUT.get() || taskbar::shutting_down() { return false; }
        if elapsed >= next {
            if attempt() { return true; }
            // While Windows' taskbar is there and frozen, both are showing.
            // Look often enough to end that soon after it answers.
            let interval = if elapsed < Duration::from_secs(30) { 1 } else if gone.get() { 5 } else { 2 };
            next = start.elapsed() + Duration::from_secs(interval);
            continue;
        }
        let millis = (next - elapsed).as_millis().max(1) as u32;
        unsafe {
            let got = MsgWaitForMultipleObjectsEx(None, millis, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            if got == WAIT_FAILED { return false; }
            let mut m = MSG::default();
            for _ in 0..32 {
                if !PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() { break; }
                if m.message == WM_QUIT && SIGNING_OUT.get() { return false; }
                let manual = m.message == host::SWITCH_OFF && m.lParam.0 == tray.window;
                if m.message == created || m.message == CHANGE || manual {
                    if attempt() { return true; }
                    if manual && !gone.get() { return_failed(tray, watcher); }
                } else {
                    DispatchMessageW(&m);
                }
            }
        }
    }
}

// Twelve five-second windows tolerate a late tray through a 48 s stall.
// Its process handle is still in every wait, independent of these pings.
const TRAY_MISSES: u8 = 12;

// Only the two owners can answer their own outstanding challenge.
#[derive(Default)]
struct Heartbeats {
    tray: u8,
    dock: Option<u64>,
    dock_due: Duration,
    tray_due: Duration,
    period: Duration,
}
impl Heartbeats {
    fn cadence(&mut self, now: Duration, full: bool) {
        self.period = if full { Duration::from_secs(crate::recovery::FULLSCREEN_PING_SECONDS) } else { PING };
        if self.dock.is_none() { self.dock_due = now + self.period; }
        if self.tray == 0 { self.tray_due = now + self.period; }
    }

    fn dock_wait(&self) -> Duration {
        Duration::from_secs(if self.period == PING { 3 } else { 5 })
    }

    fn allow_late_wake(&mut self, now: Duration) {
        // A late wake can mean the whole machine was stalled or asleep.
        // Let an outstanding answer arrive before charging another miss.
        if self.dock.is_some() && now.saturating_sub(self.dock_due) > Duration::from_secs(1) {
            self.dock_due = now + self.dock_wait();
        }
        if self.tray != 0 && now.saturating_sub(self.tray_due) > Duration::from_secs(1) {
            self.tray_due = now + Duration::from_secs(5);
        }
    }

    fn due(&self) -> Duration { self.dock_due.min(self.tray_due) }

    fn reply(&mut self, msg: &MSG, tray: Host, dock: Host, policy: &mut Recovery, now: Duration) {
        match msg.message {
            host::TRAY_PONG if msg.wParam.0 == std::process::id() as usize && msg.lParam.0 == tray.window => {
                self.tray = 0;
                self.tray_due = now + self.period;
            }
            host::DOCK_PONG if msg.lParam.0 == dock.window && self.dock == Some(msg.wParam.0 as u64) => {
                self.dock = None;
                self.dock_due = now + self.period;
                policy.on(Event::Pong(msg.wParam.0 as u64), now.as_secs());
            }
            _ => return,
        }
        // Share the next wake whenever both owners are responsive.
        if self.tray == 0 && self.dock.is_none() {
            self.tray_due = now + self.period;
            self.dock_due = self.tray_due;
        }
    }
}

fn watch(home: &Path, fake: u32, tray: Host, dock: Host, seconds: u64) -> Option<u32> {
    #[cfg(feature = "released")]
    if !real_tray(tray) {
        return None;
    }
    unsafe {
        use windows::Win32::UI::HiDpi::*;
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut lock = Some(Lock::take(fake)?);
    let path = home.join(host::MARKER);
    let mut shell = Shell::new(&path, fake);
    let mut policy = Recovery::default();
    let pid = std::process::id();
    let class = w!("Rocker.Taskbar.Watcher");
    let (window, created, handles) = unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            lpszClassName: class,
            ..Default::default()
        });
        (
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class,
                class,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
            .ok()?,
            RegisterWindowMessageW(w!("TaskbarCreated")),
            [
                OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, tray.pid).ok()?,
                dock_process(dock)?,
            ],
        )
    };
    stamp(window);
    // The launcher can start us before the tray has received and verified
    // our process handle. Never reveal a bar until both sides agree.
    let ready = || ask(tray, host::WATCH_READY, pid as usize, window);
    let started_wait = Instant::now();
    while !ready() {
        if started_wait.elapsed() >= Duration::from_secs(3)
            || handles.iter().any(|&h| unsafe { WaitForSingleObject(h, 0) } != WAIT_TIMEOUT)
            || ending() { return None; }
        std::thread::sleep(Duration::from_millis(40));
    }
    if created == 0
        || !shell.arm(window)
        || !ask(dock, host::PING, 0, window)
    {
        return None;
    }
    for event in [Event::UseDock, Event::DockFrame, Event::StartReady] {
        policy.on(event, 0);
    }
    if policy.on(Event::WatcherReady, 0) != [Order::SaveShellState] { return None; }
    let (auto_hide_before, original) = shell.save()?;
    let Some(marker) = taskbar::Marker::read(&path) else {
        // No change to Explorer yet. Never start an unidentifiable take.
        let _ = std::fs::remove_file(&path);
        return None;
    };
    let armed = ask(dock, host::ARMED, 0, window);
    let started = Instant::now();
    let mut pending = Heartbeats::default();
    let mut multiple = false;
    let mut tray_hung = false;
    let limit = if seconds == 0 {
        Duration::MAX
    } else {
        Duration::from_secs(seconds)
    };
    let alive = || unsafe {
        handles
            .iter()
            .all(|&h| WaitForSingleObject(h, 0) == WAIT_TIMEOUT)
    };
    // Don't take Windows away on a promise to show a frame later.
    // The key and the saved choice still wait for TAKEN below.
    let revealed = armed && alive() && ready() && shell.ready() && ask(dock, host::HANDOVER, 0, window);
    // Leave Windows up through a short stall. Repeated show messages
    // must neither spend the second chance early nor postpone it.
    let check_again = Cell::new(None::<Duration>);
    let slow = Cell::new(false);
    let yielding = Cell::new(false);
    let dock_ready = || {
        if yielding.get() { return false; }
        // The main wait knows which owner ended, and replaces a dock that
        // crashed. Giving up here would lose that for a crash during a hide.
        if !alive() { return false; }
        if check_again.get().is_some_and(|at| started.elapsed() < at) { return false; }
        // A slow but pumping dock must also get the longer check after
        // the shell state call in the same hide attempt.
        if ask_within(dock, host::CHECK_BAR, 0, window, if slow.get() { 300 } else { 100 }) {
            check_again.set(None);
            return true;
        }
        if !alive() { return false; }
        if check_again.get().is_some() {
            yielding.set(true);
        } else {
            slow.set(true);
            check_again.set(Some(started.elapsed() + Duration::from_secs(1)));
        }
        false
    };
    let mut hidden = policy.on(Event::SavedShellState, 0) == [Order::HideTaskbar]
        && revealed && shell.hide(None, &dock_ready);
    // One slow answer costs a second here too, not the whole take.
    if !hidden && !yielding.get() && let Some(at) = check_again.get() {
        std::thread::sleep(at.saturating_sub(started.elapsed()));
        hidden = !ending() && shell.hide(None, &dock_ready);
    }
    let mut chosen = false;
    let mut repeated_show = false;
    let mut shows = std::collections::VecDeque::new();
    let mut peek: Option<crate::peek::Peek> = None;
    let mut retry = false;
    let mut shutdown = false;
    let mut held = None;
    // Since when a new taskbar has refused to hide.
    let mut busy: Option<Duration> = None;
    let mut looked = Duration::ZERO;
    let mut reservation = crate::reservation::Reservation::new(fake, dock.window);
    // A taskbar can be rebuilt before Windows sends TaskbarCreated, or
    // without it. Both paths reattach to the same verified shell.
    let reconnect = |shell: &mut taskbar::Shell<'_>, reservation: &mut crate::reservation::Reservation,
                     policy: &mut Recovery, now: Duration| {
        if policy.on(Event::ExplorerStarted, now.as_secs()) != [Order::HideTaskbar]
            || !shell.arm(window) || !shell.hide(None, &dock_ready) { return false; }
        reservation.sync(home, true);
        unsafe {
            let _ = PostMessageW(Some(crate::watcher::window(dock)), WM_DISPLAYCHANGE, WPARAM(0), LPARAM(0));
        }
        true
    };
    let acknowledged = hidden && alive();
    if acknowledged
        && unsafe {
            PostMessageW(
                Some(crate::watcher::window(tray)),
                host::TAKEN,
                WPARAM(pid as usize),
                LPARAM(window.0 as isize),
            )
            .is_ok()
        }
    {
        reservation.sync(home, false);
        pending.cadence(started.elapsed(), false);
        'run: loop {
            stamp(window);
            let now = started.elapsed();
            if now >= limit || yielding.get() {
                break;
            }
            // The ordinary wait includes Explorer's process. Look more
            // often only after it exits, while waiting for its replacement.
            if check_again.get().is_none() { slow.set(false); }
            let due = if let Some(at) = check_again.get() {
                pending.due().min(at)
            } else if !shell.armed() || busy.is_some() {
                pending.due().min(looked + Duration::from_secs(1))
            } else {
                pending.due()
            };
            if now >= due {
                // A wake can deliver the timer and an already queued reply
                // together. Drain replies before counting either miss.
                let mut m = MSG::default();
                for _ in 0..32 {
                    if !unsafe { PeekMessageW(&mut m, Some(window), host::TRAY_PONG, host::DOCK_PONG, PM_REMOVE) }.as_bool() {
                        break;
                    }
                    if m.message == WM_QUIT {
                        shutdown = m.wParam.0 != 0;
                        break 'run;
                    }
                    pending.reply(&m, tray, dock, &mut policy, now);
                }
                if taskbar::multiple(fake) {
                    multiple = true;
                    break;
                }
                // While Explorer restarts there's no taskbar, or one that can't
                // answer yet. Keep Rocker's, and look again at the next check.
                // The news that Windows showed its bar can be lost too.
                if shell.missing() {
                    busy = None;
                    check_again.set(None);
                } else {
                    let ready = if !shell.unchanged() || busy.is_some() {
                        drop(peek.take());
                        reconnect(&mut shell, &mut reservation, &mut policy, now)
                    } else {
                        peek.is_some() || !shell.showing() || shell.hide(None, &dock_ready)
                    };
                    if ready {
                        busy = None;
                    } else if now.saturating_sub(*busy.get_or_insert(now)) >= Duration::from_secs(30) {
                        break 'run;
                    }
                    // If Explorer itself stopped answering, there may have
                    // been no dock probe at the deadline. Avoid a busy loop.
                    if check_again.get().is_some_and(|at| started.elapsed() >= at) {
                        check_again.set(None);
                    }
                }
                let now = started.elapsed();
                looked = now;
                pending.allow_late_wake(now);
                if now >= pending.tray_due {
                    // Explorer work above can itself take time. A reply
                    // posted during that work still counts at the deadline.
                    if pending.tray == TRAY_MISSES {
                        let mut reply = MSG::default();
                        for _ in 0..32 {
                            if !unsafe { PeekMessageW(&mut reply, Some(window), host::TRAY_PONG, host::TRAY_PONG, PM_REMOVE) }.as_bool() {
                                break;
                            }
                            if reply.message == WM_QUIT {
                                shutdown = reply.wParam.0 != 0;
                                break 'run;
                            }
                            pending.reply(&reply, tray, dock, &mut policy, started.elapsed());
                            if pending.tray == 0 { continue 'run; }
                        }
                        tray_hung = true;
                        break;
                    }
                    pending.tray += 1;
                    pending.tray_due = started.elapsed() + Duration::from_secs(5);
                    unsafe {
                        let _ = PostMessageW(Some(crate::watcher::window(tray)), host::TRAY_PING,
                            WPARAM(pid as usize), LPARAM(window.0 as isize));
                    }
                }
                if now >= pending.dock_due {
                    pending.dock_due = started.elapsed() + pending.dock_wait();
                    if let Some(seq) = pending.dock.take()
                        && policy.on(Event::Timeout(seq), now.as_secs()).contains(&Order::ReplaceFrozenDock)
                    {
                        // A timeout is not evidence of a process crash.
                        break;
                    }
                    if let [Order::Ping(seq)] = policy.on(Event::Tick, now.as_secs()).as_slice() {
                        pending.dock = Some(*seq);
                        unsafe {
                            let _ = PostMessageW(Some(crate::watcher::window(dock)), host::PING,
                                WPARAM(*seq as usize), LPARAM(window.0 as isize));
                        }
                    }
                }
                continue;
            }
            let mut sleep = limit.min(due) - now;
            if let Some(p) = peek.as_mut() {
                let left = p.remaining(shell.current());
                if left.is_zero() {
                    // Release Escape and input observation before asking
                    // Explorer to hide, even when Explorer is slow.
                    drop(peek.take());
                    if shell.unchanged() && !shell.hide(None, &dock_ready) {
                        if taskbar::shutting_down() { break; }
                        // The next check tries again, for up to 30 s.
                        busy.get_or_insert(started.elapsed());
                    }
                    continue;
                }
                sleep = sleep.min(left);
            }
            let timeout = sleep.as_millis().max(1) as u32;
            let sources = [handles[0], handles[1], shell.process()];
            let count = if sources[2].is_invalid() { 2 } else { 3 };
            let wait = unsafe {
                MsgWaitForMultipleObjectsEx(
                    Some(&sources[..count]),
                    timeout,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                )
            };
            if wait == WAIT_TIMEOUT {
                continue;
            }
            if wait.0 == 1 {
                retry = policy
                    .on(Event::DockExited, now.as_secs())
                    .contains(&Order::StartDock);
                break;
            }
            if wait.0 == 2 && count == 3 {
                shell.disarm();
                drop(peek.take());
                check_again.set(None);
                continue;
            }
            if wait.0 != count as u32 {
                break;
            }
            let mut m = MSG::default();
            // Bound the batch so neither a busy desktop nor repeated shows
            // can starve a process exit or the trial deadline.
            for _ in 0..32 {
                if !unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    break;
                }
                let dismiss = peek
                    .as_mut()
                    .is_some_and(|p| p.dismiss(m.message, m.wParam.0, m.lParam, shell.current()))
                    || (peek.is_some()
                        && (m.message == host::END_PEEK
                            || m.message == CHANGE
                            || m.message == created && !shell.unchanged()));
                if dismiss {
                    drop(peek.take());
                    if shell.unchanged() && !shell.hide(None, &dock_ready) {
                        if taskbar::shutting_down() { break 'run; }
                        busy.get_or_insert(started.elapsed());
                    }
                }
                match m.message {
                    host::PEEK if m.lParam.0 == dock.window => {
                        if peek.take().is_some() {
                            if shell.unchanged() && !shell.hide(None, &dock_ready) { busy.get_or_insert(started.elapsed()); }
                            continue;
                        }
                        let result = if !shell.unchanged() {
                            Err("Explorer changed".to_string())
                        } else {
                            crate::peek::Peek::open(window, fake != 0, shell.current(), m.wParam.0, &dock_ready)
                        };
                        if yielding.get() { break 'run; }
                        if let Ok(watch) = result {
                            peek = Some(watch);
                        } else if let Err(reason) = result {
                            crate::run::failed(home, "hidden icons", &reason);
                            unsafe {
                                let _ = PostMessageW(Some(crate::watcher::window(dock)), host::PEEK_FAILED,
                                    WPARAM(0), LPARAM(window.0 as isize));
                            }
                            // Last resort only. Never lend a replacement shell or
                            // put a bar over a game that started during discovery.
                            if alive() && shell.unchanged() && (fake != 0 || !crate::run::game_in_front())
                                && shell.unclip() {
                                peek = crate::peek::Peek::fallback(window, fake != 0, shell.current());
                                if peek.is_some() { continue; }
                            }
                            // hide() retries a slow Explorer for up to a second.
                            if shell.unchanged() && !shell.hide(None, &dock_ready) {
                                if taskbar::shutting_down() { break 'run; }
                                busy.get_or_insert(started.elapsed());
                            }
                        }
                    }
                    #[cfg(not(feature = "released"))]
                    0x806f if fake != 0 => std::thread::sleep(Duration::from_secs(45)),
                    host::TRAY_PONG | host::DOCK_PONG => {
                        pending.reply(&m, tray, dock, &mut policy, started.elapsed());
                    }
                    host::END_PEEK | host::GAME_LEFT if m.lParam.0 == dock.window => {
                        pending.cadence(started.elapsed(), m.message == host::END_PEEK);
                    }
                    host::RESERVE if m.lParam.0 == tray.window => reservation.sync(home, false),
                    host::SWITCH_OFF if m.lParam.0 == dock.window => break 'run,
                    host::SWITCH_OFF if m.lParam.0 == tray.window => {
                        chosen = true;
                        break 'run;
                    }
                    WM_QUIT => {
                        shutdown = m.wParam.0 != 0;
                        break 'run;
                    }
                    taskbar::SHOW => {
                        // Explorer can replace just the window without
                        // broadcasting TaskbarCreated. Reattach through
                        // the same verified route, never via a stale HWND.
                        if HWND(m.wParam.0 as _) != shell.current() {
                            if !shell.unchanged() {
                                unsafe { let _ = PostMessageW(Some(window), created, WPARAM(0), LPARAM(0)); }
                            }
                            continue;
                        }
                        if peek.is_some() { continue; }
                        let old = shell.shows;
                        if !shell.hide(Some(HWND(m.wParam.0 as _)), &dock_ready) {
                            if taskbar::shutting_down() { break 'run; }
                            // The next check tries again.
                            busy.get_or_insert(started.elapsed());
                            // Each refusal takes about a second. Say it's alive before the next.
                            break;
                        }
                        if old != shell.shows {
                            let at = started.elapsed();
                            while shows
                                .front()
                                .is_some_and(|s| at.saturating_sub(*s) > Duration::from_secs(2))
                            {
                                shows.pop_front();
                            }
                            shows.push_back(at);
                            if shows.len() >= 8 {
                                repeated_show = true;
                                break 'run;
                            }
                            unsafe {
                                let _ = PostMessageW(
                                    Some(crate::watcher::window(dock)),
                                    host::REHIDDEN,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                    }
                    n if n == created || n == CHANGE => {
                        // Icon hosts also broadcast TaskbarCreated. Only a
                        // replacement shell needs a new hook and auto-hide.
                        if taskbar::multiple(fake) {
                            multiple = true;
                            break 'run;
                        }
                        if shell.missing() { continue; }
                        let ready = if shell.unchanged() && busy.is_none() {
                            if n == CHANGE {
                                reservation.sync(home, true);
                            }
                            n != CHANGE || shell.hide(Some(shell.current()), &dock_ready)
                        } else {
                            reconnect(&mut shell, &mut reservation, &mut policy, now)
                        };
                        if ready {
                            busy = None;
                        } else {
                            if taskbar::shutting_down() { break 'run; }
                            busy.get_or_insert(started.elapsed());
                            break;
                        }
                    }
                    _ => unsafe {
                        DispatchMessageW(&m);
                    },
                }
            }
        }
    }
    drop(peek);
    if shutdown || SIGNING_OUT.get() || taskbar::shutting_down() {
        // Sign-out can still be cancelled after our process exits.
        policy.on(Event::Shutdown, 0);
        shutdown = true;
    }
    let mut crash = None;
    if !shutdown && seconds == 0 && unsafe { WaitForSingleObject(handles[0], 0) } == WAIT_OBJECT_0 {
        // When the tray next starts it needs the time of loss, even if
        // the user waited hours before starting it again.
        policy.on(Event::TrayLost, started.elapsed().as_secs());
        let mut code = 0;
        if unsafe { GetExitCodeProcess(handles[0], &mut code) }.is_ok() && crashed(code) {
            crash = Some(code);
        }
        if let Ok(time) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            let _ = std::fs::write(home.join(host::TRAY_LOSS), time.as_secs().to_string());
        }
    }
    if seconds != 0 && fake == 0 {
        let (screen, work) = crate::watch::screens();
        held = Some(screen.bottom() - work.bottom());
    }
    let began = Instant::now();
    // The dock can die during reveal or while Explorer processes SW_HIDE.
    // Charge a crash only when the process actually exited.
    if armed && !acknowledged && unsafe { WaitForSingleObject(handles[1], 0) } == WAIT_OBJECT_0 {
        retry = policy
            .on(Event::DockExited, started.elapsed().as_secs())
            .contains(&Order::StartDock);
    }
    let game = retry
        && if fake != 0 {
            home.join("fullscreen-fixture.txt").is_file()
        } else {
            crate::run::game_in_front()
        };
    policy.on(Event::UseWindows, started.elapsed().as_secs());
    // Release the icon host first, but keep the only usable bar alive.
    let running = || unsafe { WaitForSingleObject(handles[1], 0) == WAIT_TIMEOUT };
    let return_time = if yielding.get() { 100 } else { 500 };
    if running() { let _ = ask_within(dock, host::RETURN, 1, window, return_time); }
    reservation.release();
    // Rocker's taskbar goes once, the moment Windows' is back.
    let gone = Cell::new(false);
    let up = || {
        if !gone.replace(true) && running() && !ask_within(dock, host::RETURN, 0, window, return_time) {
            unsafe {
                let _ = TerminateProcess(handles[1], 1);
                WaitForSingleObject(handles[1], 500);
            }
        }
    };
    // Explorer can already be back. A disk stall reading the record
    // mustn't leave a frozen dock over a working Windows taskbar.
    if yielding.get() && taskbar::windows_ready(home) { up(); }
    if !path.exists() {
        // The record is gone, but his own auto-hide choice is still known here.
        // Explorer can be away now and come back with Rocker's.
        let _ = std::fs::write(home.join(taskbar::OWED), (2 | usize::from(original)).to_string());
    }
    let mut restored = marker.superseded(&path) || shell.restore(2000, &up);
    if !restored {
        retry = false;
        unsafe {
            let _ = SetPropW(
                window,
                windows::core::PCWSTR(crate::wide(host::WAITING).as_ptr()),
                Some(HANDLE(1 as _)),
            );
        }
        drop(lock.take());
        if acknowledged && !gone.get() { return_failed(tray, window); }
        if !shutdown && !SIGNING_OUT.get() && !taskbar::shutting_down() {
            restored = wait_for_shell(home, created, window, tray, marker, &gone, &up);
        }
        if !restored && (shutdown || SIGNING_OUT.get() || taskbar::shutting_down()) {
            // A cancelled sign-out may leave these processes as the last
            // owners. Bound this final effort even when Explorer is slow.
            let until = if shutdown { began } else { Instant::now() } + Duration::from_secs(3);
            while Instant::now() < until {
                std::thread::sleep(Duration::from_millis(100));
                let left = until.saturating_duration_since(Instant::now()).as_millis();
                if left == 0 { break; }
                restored = taskbar::rescue_for(home, Some(marker), left.min(2000) as u32, &up);
                if restored { break; }
            }
        }
    }
    // Something else may have given Windows' taskbar back.
    if restored { up(); }
    #[cfg(not(feature = "released"))]
    if fake != 0 {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(home.join("watcher.log"))
        {
            let _ = writeln!(
                f,
                "dock {} hidden {hidden} acknowledged {acknowledged} restored {restored} retry {retry}",
                dock.pid
            );
        }
    }
    if seconds != 0 {
        let auto_hide_after = shell.auto_hide();
        let setting_confirmed = restored && auto_hide_after == Some(original) && !home.join(taskbar::OWED).exists();
        let report = serde_json::json!({"hidden":hidden,"reshows":shell.shows,"bottom_reserved_px":held,
            "auto_hide_before":auto_hide_before,"auto_hide_after":auto_hide_after,"setting_confirmed":setting_confirmed,
            "restored":restored,"restore_ms":began.elapsed().as_millis(),"elapsed_ms":started.elapsed().as_millis()});
        let _ = std::fs::write(home.join("dock-trial.json"), report.to_string());
    }
    if let Some(code) = crash && restored && !chosen && !shutdown {
        // A replacement watcher may already own a later handover if the
        // old one had to wait for Explorer. Never compete with it.
        if lock.is_none() { lock = Lock::take(fake); }
        if lock.is_some() && !path.exists() && !ending() {
            let result = reserve_restart(home);
            // Let the new tray start its own watcher straight away.
            drop(lock.take());
            if !ending() {
                restart_tray(home, tray.pid, code, result);
            }
        }
    }
    Some(if chosen && restored && seconds == 0 {
        host::CHOSEN_WINDOWS
    } else if multiple {
        host::MULTIPLE
    } else if tray_hung {
        host::TRAY_HUNG
    } else if repeated_show {
        host::RESHOW_LIMIT
    } else if retry && restored && seconds == 0 && game {
        host::FULL_SCREEN
    } else if retry && restored && seconds == 0 {
        host::RETRY
    } else {
        0
    })
}

fn ending() -> bool {
    ENDING.get() || SIGNING_OUT.get() || taskbar::shutting_down()
}

fn crashed(code: u32) -> bool {
    code == 101 || code >= 0x8000_0000
}

// Separate from the dock's own crash budget. Persist before starting a
// replacement so even a crashing replacement can't form a restart loop.
fn reserve_restart(home: &Path) -> std::io::Result<bool> {
    use std::{fs, io::{Error, ErrorKind, Write}, time::{SystemTime, UNIX_EPOCH}};
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(Error::other)?.as_secs();
    let stamp = home.join("taskbar-tray-restart.txt");
    match fs::read_to_string(&stamp) {
        Ok(last) => {
            let last = last.parse::<u64>().map_err(Error::other)?;
            if now.saturating_sub(last) < 600 { return Ok(false); }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut f = fs::File::create(stamp)?;
    write!(f, "{now}")?;
    f.sync_all()?;
    Ok(true)
}

fn restart_tray(home: &Path, pid: u32, code: u32, reserved: std::io::Result<bool>) {
    use std::os::windows::process::CommandExt;
    let started = reserved.and_then(|allowed| {
        if !allowed { return Ok(None); }
        let app = std::env::current_exe()?.with_file_name("rocker.exe");
        Command::new(app).arg("--tray").creation_flags(CREATE_NO_WINDOW.0)
            .spawn().map(|child| Some(child.id()))
    });
    let result = match started {
        Ok(Some(id)) => format!("restarted as {id}"),
        Ok(None) => "restart skipped within ten minutes".into(),
        Err(e) => format!("restart failed, Windows error {}", e.raw_os_error().unwrap_or_default()),
    };
    crate::run::record(home, &format!("tray {pid} crashed ({code:#010x}), {result}"));
}

#[cfg(test)]
mod restart_tests {
    use super::*;

    #[test]
    fn only_crash_codes_can_start_another_tray() {
        for code in [0, 1, 32, 100, 102, 0x7fff_ffff] { assert!(!crashed(code)); }
        for code in [101, 0x8000_0000, 0xc000_0409, u32::MAX] { assert!(crashed(code)); }
    }

    #[test]
    fn restart_budget_outlives_the_watcher() {
        let dir = std::env::temp_dir().join(format!("rocker-tray-budget-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        assert!(reserve_restart(&dir).unwrap());
        assert!(!reserve_restart(&dir).unwrap());
        let stamp = dir.join("taskbar-tray-restart.txt");
        std::fs::write(&stamp, "0").unwrap();
        assert!(reserve_restart(&dir).unwrap());
        std::fs::remove_file(stamp).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}

pub fn command(args: &[String]) -> Option<i32> {
    let mode = args.first()?.as_str();
    if !matches!(
        mode,
        "--watch-taskbar" | "--restore-taskbar" | "--watch-launcher"
    ) {
        return None;
    }
    let run = || -> Option<u32> {
        let home = Path::new(args.get(1)?);
        let fake = taskbar::shell_id(home)?;
        if mode == "--watch-launcher" {
            use std::os::windows::process::CommandExt;
            #[cfg(not(feature = "released"))]
            if fake != 0 && home.join("slow-launch").exists() {
                std::fs::write(home.join("launching"), []).ok()?;
                std::thread::sleep(Duration::from_secs(4));
            }
            let mut child = Command::new(std::env::current_exe().ok()?);
            child.arg("--watch-taskbar").args(&args[1..]);
            // The scheduler may own a kill-on-close job. Some jobs
            // forbid breakaway, so retain the independent launcher too.
            let watcher = child
                .creation_flags(CREATE_BREAKAWAY_FROM_JOB.0 | CREATE_NO_WINDOW.0)
                .spawn()
                .or_else(|_| child.creation_flags(CREATE_NO_WINDOW.0).spawn())
                .ok()?;
            return Some(watcher.id());
        }
        if mode == "--restore-taskbar" {
            return Some(if taskbar::rescue(home) { 0 } else { 1 });
        }
        watch(
            home,
            fake,
            Host::parse(args.get(2)?)?,
            Host::parse(args.get(3)?)?,
            args.get(4)?.parse::<u64>().ok().filter(|s| *s <= 300)?,
        )
    };
    Some(run().unwrap_or(1) as i32)
}
