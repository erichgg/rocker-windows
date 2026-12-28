//! The sign's window: where it goes, how long it stays, and that it never gets in the way. What it says comes from the brain.

use std::cell::RefCell;
use std::time::Duration;

use desk_search::stage::{self, Screen, Shape};
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{ComponentHandle, Timer};
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::brain::Sign;
use crate::screens::words::Tone;

// By the same rules as the app's other windows, which don't name an edition either.
#[allow(deprecated)]
mod drawn {
    slint::slint! { export { SignWindow, T } from "ui/sign.slint"; }
}
pub use drawn::{SignWindow, T};

const SHORT: Duration = Duration::from_millis(1800);
/// Bad news stays long enough to be read twice.
const LONG: Duration = Duration::from_millis(5000);

thread_local! {
    static UP: RefCell<Option<(SignWindow, Timer)>> = const { RefCell::new(None) };
}

/// Fill a new window in. Gives where it goes and how big it is, in the screen's own pixels.
pub fn make(sign: &Sign, screen: Screen) -> Result<(SignWindow, [i32; 2], [u32; 2]), slint::PlatformError> {
    let win = SignWindow::new()?;
    rocker_theme::wear!(win, T);
    desk_search::stage::follow_theme(&win);
    win.global::<T>().set_rem(Shape::new(screen, 40.0, 10.0).rem);
    win.set_muted(sign.muted);
    win.set_tone(match sign.tone {
        Tone::Good => 0,
        Tone::Bad => 1,
        Tone::Muted => 2,
    });
    win.set_head(sign.head.as_str().into());
    win.set_sub(sign.sub.as_str().into());
    win.set_keys(sign.keys.as_str().into());
    win.set_does(sign.does.as_str().into());
    let size = [win.get_wide(), win.get_tall()].map(|v| (v * screen.scale).ceil() as u32);
    Ok((win, place(screen, size), size))
}

/// In the middle, near the top. Windows' own volume sign is at the bottom.
fn place(screen: Screen, size: [u32; 2]) -> [i32; 2] {
    [screen.at[0] + (screen.size[0] - size[0] as i32) / 2, screen.at[1] + (screen.size[1] as f32 * 0.06) as i32]
}

/// Show it over whatever is in front, in place of the one that's up. Comes straight back.
pub fn show(sign: Sign, log: impl Fn(&str) + Send + 'static) {
    let long = if sign.alarm { LONG } else { SHORT };
    put_up(long, move |screen| make(&sign, screen), log);
}

/// Where the sound goes now, or why it didn't switch, in the same place.
pub fn show_output(done: Result<String, String>, log: impl Fn(&str) + Send + 'static) {
    put_up(SHORT, move |screen| make_output(&done, screen), log);
}

pub fn make_output(done: &Result<String, String>, screen: Screen) -> Result<(SignWindow, [i32; 2], [u32; 2]), slint::PlatformError> {
    let win = SignWindow::new()?;
    rocker_theme::wear!(win, T);
    desk_search::stage::follow_theme(&win);
    win.global::<T>().set_rem(Shape::new(screen, 40.0, 10.0).rem);
    win.set_output(true);
    let (Ok(says) | Err(says)) = done;
    win.set_head(says.as_str().into());
    win.set_sub(if done.is_ok() { "Sound plays here now" } else { "" }.into());
    let size = [win.get_wide(), win.get_tall()].map(|v| (v * screen.scale).ceil() as u32);
    Ok((win, place(screen, size), size))
}

type Made = Result<(SignWindow, [i32; 2], [u32; 2]), slint::PlatformError>;

fn put_up(long: Duration, make: impl FnOnce(Screen) -> Made + Send + 'static, log: impl Fn(&str) + Send + 'static) {
    let job = move || {
        let screen = Screen::of(unsafe { GetForegroundWindow() });
        // Before it's made, because that's when it's settled that it leaves the keyboard alone. How wide it is depends on its
        // words, which are only measured after, so the real place comes then.
        stage::place_next_quietly(place(screen, [1, 1]), [1, 1]);
        let shown = make(screen).and_then(|(win, [x, y], [w, h])| {
            win.window().set_position(slint::PhysicalPosition::new(x, y));
            win.window().set_size(slint::PhysicalSize::new(w, h));
            win.show().map(|_| win)
        });
        let win = match shown {
            Ok(win) => win,
            Err(e) => return log(&format!("FAILED the sign: {e}")),
        };
        stage::never_in_front(&win);
        out_of_the_way(&win);
        let timer = Timer::default();
        timer.start(slint::TimerMode::SingleShot, long, || {
            // Not from inside its own timer, because the timer is dropped with it.
            Timer::single_shot(Duration::ZERO, || {
                let old = UP.with(|u| u.borrow_mut().take());
                if let Some((win, _)) = old {
                    let _ = win.hide();
                    drop(win);
                    stage::give_back();
                }
            });
        });
        let old = UP.with(|u| u.borrow_mut().replace((win, timer)));
        if let Some((old, _)) = old {
            let _ = old.hide();
        }
    };
    let _ = stage::run(job);
}

/// Clicks go through it to the game.
fn out_of_the_way(win: &SignWindow) {
    let win = win.clone_strong();
    let _ = slint::spawn_local(async move {
        let Ok(made) = win.window().winit_window().await else { return };
        let Ok(RawWindowHandle::Win32(w)) = made.window_handle().map(|h| h.as_raw()) else { return };
        let w = HWND(w.hwnd.get() as *mut _);
        unsafe {
            SetWindowLongPtrW(w, GWL_EXSTYLE, GetWindowLongPtrW(w, GWL_EXSTYLE) | (WS_EX_LAYERED | WS_EX_TRANSPARENT).0 as isize);
            // One of these kinds is invisible until it's told how solid it is.
            let _ = SetLayeredWindowAttributes(w, COLORREF(0), 255, LWA_ALPHA);
        }
        // What was drawn before that is thrown away, and it would stay an empty box. Asking for a redraw isn't enough: the
        // toolkit only draws what has changed.
        win.set_again(true);
    });
}

/// Only for tests: is one up?
#[doc(hidden)]
pub fn up() -> bool {
    UP.with(|u| u.borrow().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_the_middle_near_the_top_of_its_own_screen() {
        for (at, size, scale) in [([0, 0], [1920, 1080], 1.0), ([-2560, 200], [2560, 1440], 1.5)] {
            let screen = Screen { at, size, work_bottom: at[1] + size[1] - 48, scale };
            let [x, y] = place(screen, [400, 90]);
            assert_eq!(x - at[0], size[0] - 400 - (x - at[0]));
            assert!(y > at[1] && y + 90 < at[1] + size[1] / 5);
        }
    }
}
