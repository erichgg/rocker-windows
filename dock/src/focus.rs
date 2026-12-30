//! One outstanding click. Requests to another UI thread are asynchronous.
//! Verify the resulting window state after the request, never in a wait loop.
use super::*;
use crate::real::{dialog, root};

pub(in super::super) const CHECK: usize = 13;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Goal {
    Front,
    Minimized,
}

impl Goal {
    fn requested(front: Option<bool>, toggle: bool, pending: Option<Self>) -> Self {
        if toggle && front.is_some_and(|active| pending.map_or(active, |g| g == Self::Front)) { Self::Minimized } else { Self::Front }
    }

    fn reached(self, minimized: bool, front: bool) -> bool {
        match self {
            Self::Minimized => minimized,
            Self::Front => !minimized && front,
        }
    }
}

#[derive(Debug, PartialEq)]
enum Next { Done, Cancel, Retry, Report }

fn decide(reached: bool, changed: bool, retried: bool) -> Next {
    if reached { Next::Done } else if changed { Next::Cancel } else if retried { Next::Report } else { Next::Retry }
}

fn owner(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)); }
    pid
}

/// Rocker's own window fills a screen that isn't the main one, and Windows has been told it's full screen there.
pub fn fills_another_screen() -> bool {
    let Some(window) = rocker(false) else { return false };
    let mut at = RECT::default();
    let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // Safety: plain questions about a window, into structs of our own. One that's gone fails.
    let known = unsafe {
        !IsIconic(window).as_bool() && GetWindowRect(window, &mut at).is_ok()
            && GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut screen).as_bool()
    };
    known && screen.dwFlags & 1 == 0 && at.left <= screen.rcWork.left && at.top <= screen.rcWork.top
        && at.right >= screen.rcWork.right && at.bottom >= screen.rcWork.bottom
}

fn rocker(fake: bool) -> Option<HWND> {
    let name = if fake {
        let label = std::env::var("DESK_CONTROL_TEST").ok().filter(|s| !s.is_empty())?;
        wide(&format!("desk-control-test{label}-window"))
    } else { wide("desk-control-main-window") };
    list::Desk::all(&Real).into_iter().map(|id| HWND(id as _)).find(|w| unsafe {
        IsWindowVisible(*w).as_bool() && !GetPropW(*w, PCWSTR(name.as_ptr())).is_invalid()
    })
}

#[cfg(not(feature = "released"))]
fn fixture_app() -> Option<HWND> {
    let pid: u32 = std::env::var("ROCKER_FAKE_SHELL").ok()?.parse().ok().filter(|p| *p != 0)?;
    let (bar, _) = crate::taskbar::explorer_tray(pid)?;
    let app = unsafe { HWND(GetPropW(bar, w!("Rocker.Fake.App")).0) };
    (owner(app) == pid).then_some(app)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target { window: HWND, pid: u32 }

impl Target {
    fn new(window: HWND) -> Self { Self { window, pid: owner(window) } }

    fn valid(self) -> bool {
        self.pid != 0 && owner(self.window) == self.pid && unsafe { IsWindowVisible(self.window).as_bool() }
    }

    fn front(self, fake: bool) -> bool {
        #[cfg(not(feature = "released"))]
        if fake {
            // The real input desktop is never switched. A test can supply
            // a foreground window or owned dialog on the hidden desktop.
            unsafe {
                let active = HWND(GetPropW(self.window, w!("Rocker.Fake.Front")).0);
                return !IsIconic(self.window).as_bool()
                    && (active.is_invalid() || root(active) == root(self.window));
            }
        }
        #[cfg(feature = "released")]
        let _ = fake;
        root(unsafe { GetForegroundWindow() }) == root(self.window)
    }

    fn reached(self, goal: Goal, fake: bool) -> bool {
        goal.reached(unsafe { IsIconic(self.window).as_bool() }, self.front(fake))
    }

    fn ask(self, goal: Goal, fake: bool) -> (&'static str, u32) {
        if !self.valid() { return ("window disappeared", 1400); }
        unsafe {
            // No global input or foreground calls in a fixture. Only the
            // window carrying the unique test session's marker is eligible.
            #[cfg(not(feature = "released"))]
            if fake {
                if rocker(true) != Some(self.window) && fixture_app() != Some(self.window) { return ("fixture owner", 1400); }
                if !GetPropW(self.window, w!("Rocker.Fake.DenyFocus")).is_invalid() {
                    return ("fixture refusal", 5);
                }
                if goal == Goal::Front {
                    let _ = RemovePropW(self.window, w!("Rocker.Fake.Front"));
                }
            }
            SetLastError(WIN32_ERROR(0));
            if goal == Goal::Minimized {
                let sent = ShowWindowAsync(self.window, SW_MINIMIZE).as_bool();
                return ("SW_MINIMIZE", if sent { 0 } else { GetLastError().0 });
            }
            if IsIconic(self.window).as_bool() {
                let how = if fake { SW_SHOWNOACTIVATE } else { SW_RESTORE };
                if !ShowWindowAsync(self.window, how).as_bool() { return ("SW_RESTORE", GetLastError().0); }
            }
            if fake { return ("fixture restore", 0); }
            let popup = dialog(self.window);
            SetLastError(WIN32_ERROR(0));
            let sent = SetForegroundWindow(popup).as_bool();
            ("SetForegroundWindow", if sent { 0 } else { GetLastError().0 })
        }
    }
}

pub(in super::super) struct Pending {
    target: Option<Target>,
    pub(in super::super) cell: CellId,
    key: Option<String>,
    goal: Goal,
    program: String,
    before: HWND,
    retry: bool,
    due: Instant,
    step: (&'static str, u32),
}

impl Dock {
    pub(in super::super) fn cancel_focus(&mut self) {
        if self.pending.take().is_some() {
            self.timer(CHECK, None);
            if self.view.pointer != Some(CellId::Quick) { self.stop_sound(); }
        }
    }

    fn wait_focus(&mut self, mut request: Pending, ms: u32) {
        request.due = Instant::now() + Duration::from_millis(ms.into());
        self.pending = Some(request);
        self.listen_sound(true);
        self.timer(CHECK, Some(ms));
    }

    // Only give foreground permission to the tray if it is going to act.
    // The first attempt on an existing window belongs to the dock itself.
    fn request_rocker(&self, fake: bool) -> (&'static str, u32) {
        let mut step = ("RUNNING_NOW", 0);
        if !fake && let Some(host) = self.options.host {
            unsafe {
                if let Err(e) = AllowSetForegroundWindow(host.pid) {
                    step = ("AllowSetForegroundWindow", e.code().0 as u32 & 0xffff);
                }
            }
        }
        if !self.host(host::RUNNING_NOW) { step = ("RUNNING_NOW", unsafe { GetLastError().0 }); }
        step
    }

    // Coalesce presses until the pin has a window to toggle. A middle click or New window remains an explicit new launch.
    pub(super) fn opening_pin(&mut self, key: &str, cell: CellId) -> bool {
        if let Some(p) = &self.pending
            && p.key.as_deref() == Some(key) && p.target.is_none() {
            return false;
        }
        self.cancel_focus();
        self.wait_focus(Pending {
            cell, key: Some(key.into()), program: "application".into(), target: None,
            before: unsafe { GetForegroundWindow() }, goal: Goal::Front, retry: false,
            due: Instant::now(), step: ("ShellExecuteExW", 0),
        }, 3000);
        true
    }

    pub(super) fn request_focus(&mut self, app: Option<(&str, isize)>, toggle: bool) {
        let fake = self.options.made_up.is_some();
        let (cell, program, target) = if let Some((key, id)) = app {
            let Some(i) = self.view.apps.iter().position(|a| a.key == key) else { return };
            #[cfg(not(feature = "released"))]
            let fixture = if fake && key == "made.0" { fixture_app() } else { None };
            #[cfg(feature = "released")]
            let fixture: Option<HWND> = None;
            let Some(window) = fixture.or_else(|| self.window_for(key, id)) else {
                // It may have gone between the press and the release.
                self.hear(News::Changed(id));
                if !fake && unsafe { IsWindow(Some(HWND(id as _))).as_bool() } {
                    self.failed_status("activate", &format!("{}, skipped unverified window identity", self.program(id)));
                }
                return;
            };
            let program = if fake { "Fixture.exe".into() } else { self.program(id) };
            (CellId::App(i), program, Some(Target::new(window)))
        } else {
            (CellId::Rocker, "Rocker.exe".to_string(), rocker(fake).map(Target::new))
        };
        let prior = self.pending.as_ref().filter(|p| {
            (cell == CellId::Rocker && p.cell == cell) || (target.is_some() && p.target == target)
                || (p.target.is_none() && app.is_some_and(|(key, _)| p.key.as_deref() == Some(key)))
        });
        if target.is_none() && prior.is_some_and(|p| p.target.is_none()) {
            // Keep the first launch and its original deadline.
            return;
        }
        let goal = Goal::requested(target.map(|w| w.front(fake)), toggle, prior.and_then(|p| p.target.map(|_| p.goal)));
        self.cancel_focus();
        let mut request = Pending {
            target, cell, goal, program, key: app.map(|(key, _)| key.into()), before: unsafe { GetForegroundWindow() },
            retry: false, due: Instant::now(), step: ("start Rocker", 0),
        };
        if let Some(w) = target {
            if !w.reached(goal, fake) { request.step = w.ask(goal, fake); }
            self.wait_focus(request, 160);
        } else {
            request.step = self.request_rocker(fake);
            self.wait_focus(request, 2500);
        }
    }

    // Also called on shell news while waiting for the app to be created.
    pub(in super::super) fn check_focus(&mut self, timer: bool) {
        let Some(p) = &self.pending else { return };
        if !timer && p.target.is_some() { return; }
        if timer && let Some(left) = p.due.checked_duration_since(Instant::now()) {
            // A stale tick or a tick rounded down by Windows mustn't cost
            // another full launch interval.
            self.timer(CHECK, Some(left.as_millis() as u32 + 1));
            return;
        }
        let fake = self.options.made_up.is_some();
        if self.foreground_full() { self.cancel_focus(); return; }
        let Some(mut p) = self.pending.take() else { return };
        let current = unsafe { GetForegroundWindow() };
        let changed = !fake && !current.is_invalid() && root(current) != root(p.before);
        if p.target.is_none() {
            let opened = if let Some(key) = &p.key {
                #[cfg(not(feature = "released"))]
                let test_window = if fake && key == "made.2" { fixture_app() } else { None };
                #[cfg(feature = "released")]
                let test_window: Option<HWND> = None;
                let live = self.view.apps.iter().find(|app| app.key == *key).and_then(|app| app.windows.first())
                    .and_then(|w| self.window_for(key, w.id));
                let window = test_window.or(live);
                if let Some(h) = window {
                    p.program = if fake { "Fixture.exe".into() } else { self.program(h.0 as isize) };
                }
                window
            } else { rocker(fake) };
            if let Some(w) = opened.map(Target::new) {
                if !changed || w.front(fake) {
                    p.target = Some(w);
                    p.retry = false;
                    if !w.reached(p.goal, fake) { p.step = w.ask(p.goal, fake); }
                    return self.wait_focus(p, 180);
                }
            } else if !timer {
                self.pending = Some(p);
                return;
            }
        }
        self.timer(CHECK, None);
        if self.view.pointer != Some(CellId::Quick) { self.stop_sound(); }
        // A successful shell launch need not create a window at all.
        // Never duplicate that launch or report a failure based on absence.
        if p.target.is_none() && p.key.is_some() {
            if fake { log(|| "fixture pin wait ended without a window".into()); }
            return;
        }
        let reached = p.target.is_some_and(|w| w.reached(p.goal, fake));
        let moved_on = p.target.is_some_and(|w| !w.valid()) ||
            (changed && !p.target.is_some_and(|w| w.front(fake)));
        match decide(reached, moved_on, p.retry) {
            Next::Done | Next::Cancel => {}
            Next::Retry => {
                p.retry = true;
                if p.cell == CellId::Rocker && (p.target.is_none() || p.goal == Goal::Front) {
                    let delay = if p.target.is_none() { 5000 } else { 600 };
                    let first = p.step;
                    p.step = self.request_rocker(fake);
                    log(|| format!("Rocker tray retry after {} ({})", first.0, first.1));
                    self.wait_focus(p, delay);
                } else if let Some(w) = p.target {
                    p.step = w.ask(p.goal, fake);
                    self.wait_focus(p, 380);
                }
            }
            Next::Report => {
                let action = match (p.target, p.goal) {
                    (None, _) => "open",
                    (_, Goal::Minimized) => "minimize",
                    _ => "bring forward",
                };
                self.program_failed(action, &p.program, p.step, p.cell);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fast_presses_only_toggle_once_there_is_a_window() {
        assert_eq!(Goal::requested(None, true, None), Goal::Front);
        assert_eq!(Goal::requested(None, true, Some(Goal::Front)), Goal::Front);
        assert_eq!(Goal::requested(Some(false), true, None), Goal::Front);
        assert_eq!(Goal::requested(Some(true), true, None), Goal::Minimized);
        assert_eq!(Goal::requested(Some(true), true, Some(Goal::Minimized)), Goal::Front);
        assert_eq!(Goal::requested(Some(true), false, None), Goal::Front);
    }

    #[test]
    fn foreground_result_wins_and_a_later_choice_cancels() {
        assert_eq!(decide(Goal::Front.reached(false, true), false, false), Next::Done);
        assert_eq!(decide(Goal::Minimized.reached(true, false), true, false), Next::Done);
        assert_eq!(decide(Goal::Front.reached(true, true), false, false), Next::Retry);
        assert_eq!(decide(false, false, true), Next::Report);
        assert_eq!(decide(false, true, true), Next::Cancel);
        assert_eq!(decide(false, true, false), Next::Cancel);
    }
}
