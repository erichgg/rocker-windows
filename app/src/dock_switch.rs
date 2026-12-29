//! Quick controls asks for an absolute state. Only the tray can confirm it.
//! A separate snapshot distinguishes a pending switch from a finished one.
use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*, System::Threading::GetCurrentThreadId, UI::WindowsAndMessaging::*,
};

pub const SET: u32 = WM_APP + 92;
pub const QUERY: u32 = WM_APP + 93;
const REPLY: u32 = WM_APP + 94;
pub const TIMEOUT: usize = 95;

pub const WINDOWS: usize = 0;
pub const ROCKER: usize = 1;
pub const MISSING: usize = 2;
pub const SHORTCUT: usize = 3;
pub const START: usize = 4;
pub const WATCHER: usize = 5;
pub const SAVE: usize = 6;
pub const TIME: usize = 7;
pub const RESTORE: usize = 8;
pub const FAILED: usize = 9;
pub const DISCONNECTED: usize = 10;
pub const MULTIPLE: usize = 11;

// Panel snapshots only. Keep the original active flag and request replies for other callers.
pub const WAITING: usize = 12;
pub const RETRYING: usize = 13;
pub const STARTING: usize = 14;
pub const DELAYED: usize = 15;
pub const CRASHED: usize = 16;
pub const RESHOWN: usize = 17;
pub const UNSAVED: usize = 18;
pub const UPGRADE: usize = 19;
pub const RESUMING: usize = 20;
pub const PAUSED: usize = 21;

pub fn notice(code: usize) -> &'static str {
    match code {
        MISSING => "Couldn’t find Rocker’s taskbar.",
        SHORTCUT => "Another app is using Ctrl+Alt+D.",
        FAILED => "Couldn’t start Rocker’s taskbar. Turn it on to retry.",
        START => "Start didn’t respond. Turn it on to retry.",
        TIME => "Startup took too long. Turn it on to retry.",
        WATCHER => "Couldn’t start safely. Turn it on to retry.",
        MULTIPLE => "Rocker’s taskbar works with one screen.",
        WAITING => "Waiting for full screen to end. Turn off to cancel.",
        RETRYING => "Trying again soon. Turn off to cancel.",
        STARTING => "Switching to Rocker’s taskbar…",
        RESTORE => "Restoring Windows’ taskbar…",
        RESUMING => "Restoring Windows’ taskbar first. Turn off to cancel.",
        PAUSED => "Off while a second screen is connected. It returns when Rocker next starts.",
        DELAYED => "Windows hasn’t switched back. Try again.",
        CRASHED => "It stopped twice. Turn it on to retry.",
        RESHOWN => "Windows kept bringing its taskbar back.",
        UNSAVED => "Couldn’t save. Rocker’s taskbar may return.",
        SAVE => "Couldn’t save the taskbar setting.",
        UPGRADE => "The second bar is gone. Turn this on to replace Windows’ taskbar.",
        _ => "",
    }
}

fn result(code: usize) -> Result<bool, &'static str> {
    match code {
        WINDOWS => Ok(false),
        ROCKER => Ok(true),
        MULTIPLE => Err(notice(MULTIPLE)),
        MISSING => Err("Couldn’t find Rocker’s taskbar."),
        SHORTCUT => Err("Another app is using Ctrl+Alt+D."),
        START => Err("Start didn’t respond."),
        WATCHER => Err("Couldn’t start Rocker’s taskbar safely."),
        SAVE => Err("Couldn’t save the taskbar setting."),
        TIME => Err("Rocker’s taskbar took too long."),
        RESTORE => Err("Windows hasn’t switched back. Try again."),
        DISCONNECTED => Err("Rocker’s taskbar didn’t answer."),
        _ => Err("Couldn’t switch to Rocker’s taskbar."),
    }
}

pub fn current(tray: HWND, quick: bool) -> Option<usize> {
    let mut answer = 0;
    unsafe {
        (SendMessageTimeoutW(
            tray,
            QUERY,
            if quick { 3 } else { 2 },
            0,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            300,
            &mut answer,
        ) != 0).then_some(answer)
    }
}

// Called on a worker. Creating the message queue first prevents a fast
// failure from racing the first wait. No UI thread or polling loop is needed.
pub fn request(tray: HWND, wanted: bool) -> Result<bool, &'static str> {
    let mut msg = MSG::default();
    let until = Instant::now() + Duration::from_secs(16);
    unsafe {
        PeekMessageW(&mut msg, std::ptr::null_mut(), REPLY, REPLY, PM_REMOVE);
        if PostMessageW(tray, SET, wanted as usize, GetCurrentThreadId() as isize) == 0 {
            return result(DISCONNECTED);
        }
        loop {
            let left = until.saturating_duration_since(Instant::now()).as_millis() as u32;
            if left == 0
                || MsgWaitForMultipleObjectsEx(0, std::ptr::null(), left, QS_POSTMESSAGE, 0)
                    != WAIT_OBJECT_0
            {
                return result(DISCONNECTED);
            }
            if PeekMessageW(&mut msg, std::ptr::null_mut(), REPLY, REPLY, PM_REMOVE) != 0
                && msg.message == REPLY
            {
                return result(msg.wParam);
            }
        }
    }
}

pub fn reply(tid: u32, code: usize) {
    if tid != 0 {
        unsafe {
            PostThreadMessageW(tid, REPLY, code, 0);
        }
    }
}

#[derive(Default)]
pub struct Switch {
    pub active: Cell<bool>,
    pending: RefCell<Vec<u32>>,
    // Don't give a later On request the Off reply for the previous return.
    next: RefCell<Option<Vec<u32>>>,
    /// A save is on its way to the disk. An answer waits for it, because "it's on" also says that it's saved.
    pub saving: Cell<bool>,
    owed: RefCell<Vec<(u32, usize)>>,
}

impl Switch {
    pub fn wait(&self, tid: u32) {
        if tid != 0 {
            self.pending.borrow_mut().push(tid);
        }
    }

    pub fn waiting(&self) -> bool { !self.pending.borrow().is_empty() }

    pub fn queue_on(&self, tid: u32) {
        let mut next = self.next.borrow_mut();
        let callers = next.get_or_insert_with(Vec::new);
        if tid != 0 { callers.push(tid); }
    }

    pub fn queued(&self) -> bool { self.next.borrow().is_some() }

    pub fn take_on(&self) -> bool {
        let Some(callers) = self.next.take() else { return false };
        self.pending.borrow_mut().extend(callers);
        true
    }

    pub fn finish(&self, tray: HWND, code: usize) {
        unsafe {
            KillTimer(tray, TIMEOUT);
        }
        self.active.set(code == ROCKER);
        self.owed.borrow_mut().extend(self.pending.take().into_iter().map(|tid| (tid, code)));
        if !self.saving.get() { self.saved(); }
    }

    /// Everything is on the disk, or never will be.
    pub fn saved(&self) {
        self.saving.set(false);
        for (tid, code) in self.owed.take() {
            reply(tid, code);
        }
    }

    /// Something newer decides what those who are still waiting hear.
    pub fn reopen(&self) {
        self.pending.borrow_mut().extend(self.owed.take().into_iter().map(|(tid, _)| tid));
    }
}

#[test]
fn reply_words_distinguish_the_two_states_from_failures() {
    assert_eq!(result(ROCKER), Ok(true));
    assert_eq!(result(WINDOWS), Ok(false));
    for code in MISSING..=DISCONNECTED {
        assert!(result(code).is_err());
    }
}
