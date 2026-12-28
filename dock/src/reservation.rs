//! The watcher outlives a killed dock and can explicitly release its strip.
//! The dock's own app bar listens for full-screen changes without holding space.
use crate::{bar, run, taskbar};
use std::path::Path;
use windows::{
    Win32::{Foundation::*, UI::WindowsAndMessaging::*},
    core::w,
};

pub struct Reservation {
    thread: Option<bar::Thread>,
    fake: u32,
    dock: isize,
}

impl Reservation {
    pub fn new(fake: u32, dock: isize) -> Self {
        Self {
            thread: None,
            fake,
            dock,
        }
    }

    pub fn sync(&mut self, home: &Path, reset: bool) {
        let on = run::always(Some(home));
        let strip = bar::strip(run::main_screen(), run::main_scale());
        if self.fake != 0 {
            unsafe {
                if let Some((win, _)) = taskbar::explorer_tray(self.fake) {
                    if on {
                        let _ = SetPropW(win, w!("Rocker.Fake.Held"), Some(HANDLE(strip.h as _)));
                    } else {
                        let _ = RemovePropW(win, w!("Rocker.Fake.Held"));
                    }
                }
            }
            return;
        }
        if !on {
            return self.release();
        }
        if self.thread.is_none() {
            self.thread = bar::start(self.dock, "Rocker.Taskbar.Reservation");
        }
        if let Some(t) = &self.thread {
            t.ask(if reset {
                bar::Ask::Again(Some(strip))
            } else {
                bar::Ask::Set(Some(strip))
            });
        }
    }

    pub fn release(&mut self) {
        if self.fake != 0 {
            if let Some((win, _)) = taskbar::explorer_tray(self.fake) {
                unsafe {
                    let _ = RemovePropW(win, w!("Rocker.Fake.Held"));
                }
            }
        } else if let Some(t) = self.thread.take() {
            t.leave();
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.release();
    }
}
