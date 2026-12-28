//! The window that takes the next key he presses, as the shortcut or as the talk key.

use std::cell::RefCell;

use desk_search::stage::{self, Screen, Shape};
use slint::ComponentHandle;
use slint::platform::Key;
use windows::Win32::UI::Input::KeyboardAndMouse::VkKeyScanW;

use super::shortcut::{Shortcut, key_called, key_name, may_talk};

#[allow(deprecated)] // as in sign.rs
mod drawn {
    slint::slint! { export { PickWindow, T } from "ui/pick.slint"; }
}
pub use drawn::{PickWindow, T};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Shortcut,
    TalkKey,
    /// The one that switches the sound output. He may not have one yet, and he can take it away.
    Output,
}

thread_local! {
    static OPEN: RefCell<Option<PickWindow>> = const { RefCell::new(None) };
}

/// The keys that write nothing, by the toolkit's name and ours.
const PLAIN: [(Key, &str); 21] = [
    (Key::Control, "Left Ctrl"), (Key::ControlR, "Right Ctrl"), (Key::Alt, "Left Alt"), (Key::AltGr, "Right Alt"), (Key::Shift, "Left Shift"), (Key::ShiftR, "Right Shift"),
    (Key::CapsLock, "Caps Lock"), (Key::Tab, "Tab"), (Key::Space, "Space"), (Key::Pause, "Pause"), (Key::ScrollLock, "Scroll Lock"), (Key::Insert, "Insert"), (Key::Delete, "Delete"),
    (Key::Home, "Home"), (Key::End, "End"), (Key::PageUp, "Page Up"), (Key::PageDown, "Page Down"), (Key::UpArrow, "Up"), (Key::DownArrow, "Down"), (Key::LeftArrow, "Left"), (Key::RightArrow, "Right"),
];
const FS: [Key; 24] = [
    Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10, Key::F11, Key::F12, Key::F13, Key::F14, Key::F15, Key::F16, Key::F17, Key::F18, Key::F19,
    Key::F20, Key::F21, Key::F22, Key::F23, Key::F24,
];

/// What the toolkit says was pressed, as Windows numbers it.
fn number(text: &str) -> Option<u16> {
    let c = text.chars().next()?;
    if let Some(i) = FS.iter().position(|k| char::from(*k) == c) {
        return Some(0x70 + i as u16);
    }
    if let Some((_, name)) = PLAIN.iter().find(|(k, _)| char::from(*k) == c) {
        return key_called(name);
    }
    // Ctrl and a letter can come as the letter's place in the alphabet.
    let c = if ('\u{1}'..='\u{1a}').contains(&c) { (b'a' + c as u8 - 1) as char } else { c };
    let found = unsafe { VkKeyScanW(u16::try_from(c as u32).ok()?) };
    (found != -1).then_some(found as u16 & 0xFF).filter(|k| key_name(*k).is_some())
}

/// What one press comes to.
#[derive(Debug, PartialEq)]
pub enum Pressed {
    /// Ctrl or so on the way to a shortcut.
    NotYet,
    Cancel,
    Keep,
    No(String),
    Shortcut(Shortcut),
    TalkKey(u16),
    Remove,
}

pub fn pressed(what: What, text: &str, ctrl: bool, alt: bool, shift: bool) -> Pressed {
    let one = text.chars().next();
    let is = |k: Key| one == Some(char::from(k));
    if !(ctrl || alt || shift) && (is(Key::Escape) || is(Key::Return)) {
        return if is(Key::Escape) { Pressed::Cancel } else { Pressed::Keep };
    }
    if what == What::Output && !(ctrl || alt || shift) && is(Key::Delete) {
        return Pressed::Remove;
    }
    let Some(key) = number(text) else { return Pressed::No("That key can't be used".into()) };
    match what {
        What::Shortcut | What::Output if (0xA0..=0xA5).contains(&key) => Pressed::NotYet,
        What::Shortcut | What::Output => {
            let s = Shortcut { ctrl, alt, shift, key };
            s.may_be_ours().map_or_else(Pressed::No, |_| Pressed::Shortcut(s))
        }
        What::TalkKey => may_talk(key).map_or_else(Pressed::No, |_| Pressed::TalkKey(key)),
    }
}

/// Filled in, before it's shown.
pub fn make(what: What, now: &str, screen: Screen, before: impl FnOnce([i32; 2], [u32; 2])) -> Result<PickWindow, slint::PlatformError> {
    let shape = Shape::new(screen, 40.0, 14.0);
    let [w, h] = [400.0, 164.0].map(|v: f32| (shape.rem * v / 15.0 * screen.scale).ceil() as u32);
    before([screen.at[0] + (screen.size[0] - w as i32) / 2, screen.at[1] + (screen.size[1] - h as i32) / 3], [w, h]);
    let win = PickWindow::new()?;
    rocker_theme::wear!(win, T);
    desk_search::stage::follow_theme(&win);
    win.global::<T>().set_rem(shape.rem);
    win.set_now(now.into());
    let (head, hint) = match what {
        What::Shortcut => ("Press the new shortcut", "Such as Ctrl, Alt, and a letter. Enter keeps this one, and Esc changes nothing."),
        What::Output if now.is_empty() => ("Press the keys that switch the sound output", "Such as Ctrl, Alt, and a letter. Esc changes nothing."),
        What::Output => ("Press the keys that switch the sound output", "Such as Ctrl, Alt, and a letter. Enter keeps this one, Delete removes it, and Esc changes nothing."),
        What::TalkKey => ("Press the key to hold while you talk", "A side button on the mouse works too. Enter keeps this one, and Esc changes nothing."),
    };
    win.set_head(head.into());
    win.set_hint(hint.into());
    Ok(win)
}

/// Open it. `try_it` gets each answer that's allowed, and says why not if it still can't be used. None is "keep the one I
/// have". `closed` is told whether he chose.
pub fn open(what: What, now: String, try_it: impl Fn(Option<Pressed>) -> Result<(), String> + 'static + Send, closed: impl FnOnce(bool) + 'static + Send) -> Result<(), String> {
    stage::run(move || {
        close();
        let win = match make(what, &now, Screen::here(), stage::place_next) {
            Ok(win) => win,
            Err(_) => return closed(false),
        };
        let closed = std::rc::Rc::new(RefCell::new(Some(closed)));
        let finish = move |chose: bool| {
            if let Some(closed) = closed.borrow_mut().take() {
                closed(chose);
            }
            // Not from inside its own callback.
            slint::Timer::single_shot(std::time::Duration::ZERO, close);
        };
        let weak = win.as_weak();
        let done = finish.clone();
        let answer = std::rc::Rc::new(move |p: Pressed| {
            let why = match p {
                Pressed::NotYet => return,
                Pressed::Cancel => return done(false),
                Pressed::Keep => try_it(None),
                Pressed::No(why) => Err(why),
                p => try_it(Some(p)),
            };
            match why {
                Ok(()) => done(true),
                Err(why) => weak.upgrade().iter().for_each(|w| w.set_trouble(why.as_str().into())),
            }
        });
        let by_key = answer.clone();
        win.on_key(move |text, ctrl, alt, shift| by_key(pressed(what, &text, ctrl, alt, shift)));
        win.on_mouse(move |name| {
            if let (What::TalkKey, Some(key)) = (what, key_called(&name)) {
                answer(Pressed::TalkKey(key));
            }
        });
        stage::listen(win.window(), move || finish(false), || {});
        if win.show().is_ok() {
            stage::keyboard_to(&win, |_| {});
            win.invoke_start();
        }
        OPEN.with(|o| *o.borrow_mut() = Some(win));
    })
}

fn close() {
    if let Some(win) = OPEN.with(|o| o.borrow_mut().take()) {
        let _ = win.hide();
        // Never called from one of its own callbacks (see `finish`), so it can go now. Then what it held goes back to
        // Windows, as the other two windows here do.
        drop(win);
        stage::give_back();
    }
}

#[cfg(test)]
mod tests {
    use super::super::shortcut::USUAL;
    use super::*;

    fn key(k: Key) -> String {
        char::from(k).to_string()
    }

    #[test]
    fn a_shortcut_waits_for_the_last_key() {
        let p = |t: &str, c, a, s| pressed(What::Shortcut, t, c, a, s);
        assert_eq!(p(&key(Key::Control), true, false, false), Pressed::NotYet);
        assert_eq!(p(&key(Key::Alt), true, true, false), Pressed::NotYet);
        assert_eq!(p("m", true, true, false), Pressed::Shortcut(USUAL));
        assert_eq!(p("\u{d}", true, true, false), Pressed::Shortcut(Shortcut { key: b'M' as u16, ..USUAL }), "Ctrl+M comes as Enter's own character");
        assert!(matches!(p("m", false, false, false), Pressed::No(_)));
        assert!(matches!(p("v", true, true, false), Pressed::No(why) if why.contains("already uses")));
        assert_eq!(p(&key(Key::F13), false, false, false), Pressed::Shortcut(Shortcut { ctrl: false, alt: false, shift: false, key: 0x7C }));
    }

    #[test]
    fn enter_keeps_and_esc_cancels() {
        for what in [What::Shortcut, What::TalkKey] {
            assert_eq!((pressed(what, &key(Key::Return), false, false, false), pressed(what, &key(Key::Escape), false, false, false)), (Pressed::Keep, Pressed::Cancel));
        }
    }

    #[test]
    fn only_the_output_shortcut_can_be_taken_away() {
        let delete = |what, ctrl, alt| pressed(what, &key(Key::Delete), ctrl, alt, false);
        assert_eq!(delete(What::Output, false, false), Pressed::Remove);
        assert!(matches!(delete(What::Shortcut, false, false), Pressed::No(_)) && matches!(delete(What::Output, true, true), Pressed::No(_)));
        assert_eq!(pressed(What::Output, "o", true, true, false), Pressed::Shortcut(Shortcut { key: b'O' as u16, ..USUAL }));
    }

    #[test]
    fn a_talk_key_can_be_right_ctrl_but_not_v() {
        assert_eq!(pressed(What::TalkKey, &key(Key::ControlR), true, false, false), Pressed::TalkKey(0xA3));
        assert!(matches!(pressed(What::TalkKey, "v", false, false, false), Pressed::No(_)));
    }
}
