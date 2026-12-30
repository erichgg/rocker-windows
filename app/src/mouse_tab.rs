//! The mouse's tab. Changes are only a draft here until he presses Save to mouse, which is one checked write
//! to the mouse's own memory.

use std::path::PathBuf;

use desk_control::engine::{MouseState, Stored};
use desk_control::error::{Error, Result};
use desk_control::onboard::{Action, BUTTONS, Choices, LEVELS};
use slint::winit_030::winit::{event::{ElementState, WindowEvent}, keyboard::{Key, ModifiersState, NamedKey}};
use slint::{ComponentHandle, Model, SharedString};

use crate::editor::Editor;
use crate::rows::{self, capital, model, refresh};
use crate::{Change, Desk, DeskWindow, Device, Job, message};

#[derive(Default)]
pub struct MouseTab {
    /// What it's doing now. None until it's been read once.
    pub state: Option<Result<MouseState>>,
    /// What's in its memory, and what he wants there.
    base: Option<Choices>,
    pub draft: Option<Choices>,
    /// The copy made before the last save, while it's the one Put the old settings back would use.
    copy: Option<PathBuf>,
    stored: bool,
    saving: bool,
    failed: Option<String>,
    /// The keys he pressed for a button, by their names in the mouse's memory.
    keys: Option<String>,
    test: Option<ButtonTest>,
}

const NTH: [&str; LEVELS] = ["First", "Second", "Third", "Fourth", "Fifth"];

struct ButtonTest {
    assignments: [Action; BUTTONS.len()],
    verified: [bool; BUTTONS.len()],
    last: Option<Action>,
}

impl ButtonTest {
    fn new(assignments: [Action; BUTTONS.len()]) -> Self {
        Self { assignments, verified: [false; BUTTONS.len()], last: None }
    }

    fn shared(&self, which: usize) -> bool {
        self.assignments.iter().enumerate().any(|(other, a)| other != which && *a == self.assignments[which])
    }

    fn hear(&mut self, which: usize, action: Action) {
        self.last = Some(action);
        if self.assignments.get(which) == Some(&action) && !self.shared(which) {
            self.verified[which] = true;
        }
    }
}

#[cfg(test)]
mod button_tests {
    use super::*;

    #[test]
    fn only_a_unique_matching_event_checks_the_selected_button() {
        let action = |name| Action::parse(name).unwrap();
        let mut assignments = [action("disabled"); BUTTONS.len()];
        assignments[..4].copy_from_slice(&[action("left"), action("right"), action("middle"), action("middle")]);
        let mut test = ButtonTest::new(assignments);
        test.hear(0, action("right"));
        assert!(!test.verified[0]);
        test.hear(0, action("left"));
        assert!(test.verified[0]);
        test.hear(2, action("middle"));
        assert_eq!(test.last, Some(action("middle")));
        assert!(!test.verified[2] && !test.verified[3]);
    }
}

/// The test pad delivers pointer events directly. Use the window event for mapped keys, including media keys.
fn window_key_action(event: &WindowEvent, keys: ModifiersState) -> Option<Action> {
    match event {
        WindowEvent::KeyboardInput { event, is_synthetic: false, .. } if event.state == ElementState::Pressed && !event.repeat => {
            let name = match &event.logical_key {
                Key::Named(NamedKey::MediaPlayPause) => return Action::parse("play-pause").ok(),
                Key::Named(NamedKey::MediaTrackNext) => return Action::parse("next-track").ok(),
                Key::Named(NamedKey::MediaTrackPrevious) => return Action::parse("previous-track").ok(),
                Key::Named(NamedKey::MediaStop) => return Action::parse("stop").ok(),
                Key::Named(NamedKey::AudioVolumeMute) => return Action::parse("mute").ok(),
                Key::Named(NamedKey::AudioVolumeUp) => return Action::parse("volume-up").ok(),
                Key::Named(NamedKey::AudioVolumeDown) => return Action::parse("volume-down").ok(),
                Key::Named(NamedKey::LaunchApplication2) => return Action::parse("calculator").ok(),
                Key::Named(NamedKey::BrowserBack) => return Action::parse("browser-back").ok(),
                Key::Named(NamedKey::BrowserForward) => return Action::parse("browser-forward").ok(),
                Key::Character(text) => key_name(text)?,
                Key::Named(named) => {
                    let spelling = format!("{named:?}");
                    match spelling.as_str() {
                        "Escape" => "esc".into(), "ArrowLeft" => "left-arrow".into(), "ArrowRight" => "right-arrow".into(),
                        "ArrowUp" => "up-arrow".into(), "ArrowDown" => "down-arrow".into(), "PageUp" => "page-up".into(),
                        "PageDown" => "page-down".into(), "PrintScreen" => "print-screen".into(), "CapsLock" => "caps-lock".into(),
                        _ => spelling.to_ascii_lowercase(),
                    }
                }
                _ => return None,
            };
            let mut parts: Vec<&str> = ["ctrl", "shift", "alt", "win"].into_iter()
                .zip([keys.control_key(), keys.shift_key(), keys.alt_key(), keys.super_key()])
                .filter(|(_, held)| *held).map(|(word, _)| word).collect();
            parts.push(&name);
            Action::parse(&parts.join("+")).ok()
        }
        _ => None,
    }
}

impl MouseTab {
    /// Everything about a change except the change itself. Nothing moves while a save is running.
    pub fn change(&mut self, change: impl FnOnce(&mut Choices)) {
        if let (Some(draft), false) = (&mut self.draft, self.saving) {
            change(draft);
            (self.stored, self.failed) = (false, None);
        }
    }

    /// Lowest, highest, and step.
    fn range(&self) -> (u16, u16, u16) {
        match &self.state {
            Some(Ok(m)) => m.dpi_range,
            _ => (100, 25600, 50),
        }
    }

    fn snap(&self, dpi: f32) -> u16 {
        let (lo, hi, step) = self.range();
        let step = step.max(1) as f32;
        ((dpi / step).round() * step).clamp(lo as f32, hi as f32) as u16
    }

    pub fn device(&self) -> Device {
        let (state, wrong) = match &self.state {
            None => ("Looking for it".into(), ""),
            Some(Ok(m)) => (format!("{} DPI, {} Hz", m.dpi, m.rate), ""),
            Some(Err(Error::NotFound(_))) => ("Not plugged in".into(), "not plugged in"),
            Some(Err(_)) => ("Not answering".into(), "not answering"),
        };
        let gone = matches!(self.state, Some(Err(Error::NotFound(_))));
        Device { name: if gone { "Mouse" } else { "G502 X" }.into(), kind: "mouse".into(), state: state.into(), gone, wrong: wrong.into(), ..Default::default() }
    }

    fn changes(&self, name: impl Fn(usize) -> SharedString) -> Vec<Change> {
        let (Some(was), Some(now)) = (&self.base, &self.draft) else { return Vec::new() };
        let mut all = Vec::new();
        let mut add = |differs: bool, what: SharedString, now: String| {
            if differs {
                all.push(Change { what, now: now.into() });
            }
        };
        for (i, nth) in NTH.iter().enumerate() {
            add(was.levels[i] != now.levels[i], format!("{nth} DPI level").into(), now.levels[i].to_string());
        }
        let level = |c: &Choices, i: usize| c.levels.get(i).map_or(String::new(), u16::to_string);
        add(was.start != now.start, "Starts on".into(), level(now, now.start));
        add(was.shift != now.shift, "DPI shift".into(), level(now, now.shift));
        add(was.rate != now.rate, "Polling rate".into(), now.rate.to_string());
        for (i, (a, b)) in was.buttons.iter().zip(&now.buttons).enumerate() {
            add(a != b, name(i), rows::job(&b.name()));
        }
        all
    }

    pub fn show(&self, desk: &Desk) {
        self.show_test(desk);
        desk.set_dpi_now(match &self.state {
            Some(Ok(m)) => format!("{} DPI", m.dpi).into(),
            _ => "".into(),
        });
        let known = self.base.as_ref().zip(self.draft.as_ref());
        desk.set_mouse_known(known.is_some());
        let Some((was, now)) = known else { return };

        let jobs: Vec<SharedString> = now.buttons.iter().map(|a| rows::job(&a.name()).into()).collect();
        let changed: Vec<bool> = was.buttons.iter().zip(&now.buttons).map(|(a, b)| a != b).collect();
        let button = now.buttons.get(desk.get_part() as usize);
        desk.set_own_keys(button.is_some_and(|a| a.0[..2] == [0x80, 2] && !["Copy", "Paste", "Undo", "Task view"].contains(&&*rows::job(&a.name()))));
        refresh(&desk.get_jobs(), &jobs).unwrap_or_else(|| desk.set_jobs(model(jobs)));
        refresh(&desk.get_job_changed(), &changed).unwrap_or_else(|| desk.set_job_changed(model(changed)));

        let levels: Vec<i32> = now.levels.iter().map(|&d| d as i32).collect();
        let changed: Vec<bool> = was.levels.iter().zip(&now.levels).map(|(a, b)| a != b).collect();
        let (lo, hi, _) = self.range();
        let dpi = now.levels[desk.get_level().clamp(0, LEVELS as i32 - 1) as usize].clamp(lo, hi);
        // Each step along it is the same share more, so 800 to 3200 gets a useful part of it.
        desk.set_level_place((dpi as f32 / lo as f32).ln() / (hi as f32 / lo as f32).ln());
        refresh(&desk.get_levels(), &levels).unwrap_or_else(|| desk.set_levels(model(levels)));
        refresh(&desk.get_level_changed(), &changed).unwrap_or_else(|| desk.set_level_changed(model(changed)));
        desk.set_starts(now.start as i32);
        desk.set_shifts(now.shift as i32);

        let mut rates = match &self.state {
            Some(Ok(m)) => m.rates.clone(),
            _ => Vec::new(),
        };
        rates.sort();
        desk.set_rate_place(rates.iter().position(|r| *r == now.rate).map_or(-1, |i| i as i32));
        let rates: Vec<SharedString> = rates.iter().map(|r| r.to_string().into()).collect();
        refresh(&desk.get_rates(), &rates).unwrap_or_else(|| desk.set_rates(model(rates)));

        let changes = self.changes(|i| desk.invoke_part_name(i as i32));
        let note = match (changes.len(), &self.failed) {
            _ if self.saving => "Saving to the mouse, and checking it".into(),
            (_, Some(why)) => why.clone(),
            (0, _) if self.stored => "Saved to the mouse and checked".into(),
            (0, _) => "Saved in the mouse".into(),
            (1, _) => "1 change not saved to the mouse".into(),
            (n, _) => format!("{n} changes not saved to the mouse"),
        };
        desk.set_mouse_note(note.into());
        desk.set_mouse_bad(self.failed.is_some() && !self.saving);
        desk.set_saving(self.saving);
        desk.set_can_put_back(self.copy.is_some());
        refresh(&desk.get_changes(), &changes).unwrap_or_else(|| desk.set_changes(model(changes)));
    }

    fn show_test(&self, desk: &Desk) {
        desk.set_mouse_test(self.test.is_some());
        let Some(test) = &self.test else { desk.set_mouse_test_capture(false); return };
        let which = (desk.get_part() as usize).min(BUTTONS.len() - 1);
        let expected = test.assignments[which];
        let name = expected.name();
        let status = match test.last {
            Some(heard) if heard != expected => "A different input arrived",
            Some(_) if test.shared(which) => "Input received. Other buttons use this action too.",
            Some(_) => "Input received",
            None if name.starts_with("dpi-") || name.starts_with("profile-") => "This assignment runs on the mouse",
            None if name == "disabled" => "This button is disabled",
            None => "Waiting for input",
        };
        let progress = test.verified.to_vec();
        refresh(&desk.get_mouse_test_buttons(), &progress).unwrap_or_else(|| desk.set_mouse_test_buttons(model(progress)));
        desk.set_mouse_test_count(test.verified.iter().filter(|&&yes| yes).count() as i32);
        desk.set_mouse_test_expected(rows::job(&name).into());
        desk.set_mouse_test_note(status.into());
        desk.set_mouse_test_input(test.last.map_or_else(String::new, |a| rows::job(&a.name())).into());
    }
}

/// A key as the window hears it, by its name in the mouse's memory. None for Shift and the like on their own.
fn key_name(text: &str) -> Option<String> {
    use slint::platform::Key;
    let first = text.chars().next()?;
    let special = [
        (Key::Return, "enter"), (Key::Escape, "esc"), (Key::Backspace, "backspace"), (Key::Tab, "tab"), (Key::Backtab, "tab"),
        (Key::Space, "space"), (Key::Insert, "insert"), (Key::Home, "home"), (Key::PageUp, "page-up"), (Key::Delete, "delete"),
        (Key::End, "end"), (Key::PageDown, "page-down"), (Key::RightArrow, "right-arrow"), (Key::LeftArrow, "left-arrow"),
        (Key::DownArrow, "down-arrow"), (Key::UpArrow, "up-arrow"), (Key::Pause, "pause"), (Key::SysReq, "print-screen"),
        (Key::F1, "f1"), (Key::F2, "f2"), (Key::F3, "f3"), (Key::F4, "f4"), (Key::F5, "f5"), (Key::F6, "f6"), (Key::F7, "f7"),
        (Key::F8, "f8"), (Key::F9, "f9"), (Key::F10, "f10"), (Key::F11, "f11"), (Key::F12, "f12"),
    ];
    if let Some((_, name)) = special.iter().find(|(k, _)| char::from(k.clone()) == first) {
        return Some(name.to_string());
    }
    // With Shift held, the window hears what the key types.
    const SHIFTED: &str = "!1@2#3$4%5^6&7*8(9)0";
    let first = SHIFTED.find(first).filter(|i| i % 2 == 0).map_or(first, |i| SHIFTED.as_bytes()[i + 1] as char);
    let mark = match first {
        '-' | '_' => "minus",
        '=' | '+' => "equals",
        '[' | '{' => "left-bracket",
        ']' | '}' => "right-bracket",
        '\\' | '|' => "backslash",
        ';' | ':' => "semicolon",
        '\'' | '"' => "quote",
        '`' | '~' => "backtick",
        ',' | '<' => "comma",
        '.' | '>' => "period",
        '/' | '?' => "slash",
        c if c.is_ascii_alphanumeric() => return Some(c.to_ascii_lowercase().to_string()),
        _ => return None,
    };
    Some(mark.into())
}

impl Editor {
    fn draft(&self, ui: &DeskWindow, what: &str, change: impl FnOnce(&mut Choices)) {
        if ui.global::<Desk>().get_mouse_test() { return; }
        self.commit(ui, what, || self.mouse.borrow_mut().change(change));
    }

    pub fn part_picked(&self, ui: &DeskWindow, part: i32) {
        let desk = ui.global::<Desk>();
        desk.set_part(part);
        self.stop_recording(&desk);
        if let Some(test) = &mut self.mouse.borrow_mut().test { test.last = None; }
        self.show(ui);
    }

    pub fn mouse_test(&self, ui: &DeskWindow, on: bool) {
        let desk = ui.global::<Desk>();
        self.stop_recording(&desk);
        desk.set_mouse_test_capture(false);
        let mut mouse = self.mouse.borrow_mut();
        if on { desk.set_part(0); }
        mouse.test = mouse.base.as_ref().filter(|_| on && !mouse.saving).map(|base| ButtonTest::new(base.buttons));
        mouse.show_test(&desk);
    }

    pub fn mouse_test_retry(&self, ui: &DeskWindow) {
        let desk = ui.global::<Desk>();
        let mut mouse = self.mouse.borrow_mut();
        if let Some(test) = &mut mouse.test { test.last = None; }
        mouse.show_test(&desk);
    }

    pub fn mouse_test_event(&self, ui: &DeskWindow, event: &WindowEvent, keys: ModifiersState) -> bool {
        let desk = ui.global::<Desk>();
        if !desk.get_mouse_test() { return false; }
        if matches!(event, WindowEvent::Focused(false)) {
            self.mouse_test(ui, false);
            return false;
        }
        if desk.get_top() != 0 || desk.get_selected() != 4 || !desk.get_panel().is_empty() || !desk.get_mouse_test_capture() {
            return false;
        }
        let Some(action) = window_key_action(event, keys) else { return false };
        if action.name() == "esc" { self.mouse_test(ui, false); return true; }
        self.mouse_test_input(&desk, action);
        true
    }

    pub fn mouse_test_pointer(&self, ui: &DeskWindow, action: &str) {
        let desk = ui.global::<Desk>();
        if desk.get_top() != 0 || desk.get_selected() != 4 || !desk.get_panel().is_empty() { return; }
        if let Ok(action) = Action::parse(action) { self.mouse_test_input(&desk, action); }
    }

    fn mouse_test_input(&self, desk: &Desk, action: Action) {
        let mut mouse = self.mouse.borrow_mut();
        if let Some(test) = &mut mouse.test {
            test.hear(desk.get_part() as usize, action);
            mouse.show_test(desk);
        }
    }

    fn stop_recording(&self, desk: &Desk) {
        self.mouse.borrow_mut().keys = None;
        desk.set_recording(false);
        desk.set_recorded(model(Vec::new()));
    }

    pub fn job_picked(&self, ui: &DeskWindow, words: &str) {
        let desk = ui.global::<Desk>();
        if words == "Keys you press" {
            self.stop_recording(&desk);
            return desk.set_recording(true);
        }
        let (part, words) = (desk.get_part() as usize, words.to_string());
        self.draft(ui, "button job", |c| {
            // The same words can stand for two actions, so one that already says this is left alone.
            if rows::job(&c.buttons[part].name()) != words
                && let Ok(action) = Action::parse(&rows::job_name(&words))
            {
                c.buttons[part] = action;
            }
        });
    }

    pub fn key_heard(&self, ui: &DeskWindow, text: &str, held: [bool; 3]) {
        let Some(key) = key_name(text) else { return };
        let mut keys: Vec<&str> = ["ctrl", "shift", "alt"].into_iter().zip(held).filter(|(_, on)| *on).map(|(n, _)| n).collect();
        keys.push(&key);
        let keys = keys.join("+");
        ui.global::<Desk>().set_recorded(model(rows::key_words(&keys).into_iter().map(Into::into).collect()));
        self.mouse.borrow_mut().keys = Some(keys);
    }

    pub fn keys_used(&self, ui: &DeskWindow) {
        let keys = self.mouse.borrow_mut().keys.take();
        let desk = ui.global::<Desk>();
        self.stop_recording(&desk);
        if let Some(action) = keys.and_then(|k| Action::parse(&k).ok()) {
            let part = desk.get_part() as usize;
            self.draft(ui, "button job", |c| c.buttons[part] = action);
        }
    }

    pub fn level_moved(&self, ui: &DeskWindow, place: f32) {
        let level = ui.global::<Desk>().get_level() as usize;
        let mouse = &mut *self.mouse.borrow_mut();
        let (lo, hi, _) = mouse.range();
        let dpi = mouse.snap(lo as f32 * (hi as f32 / lo as f32).powf(place));
        mouse.change(|c| c.levels[level] = dpi);
    }

    pub fn level_typed(&self, ui: &DeskWindow, text: &str) {
        let Ok(dpi) = text.trim().parse::<f32>() else { return };
        let level = ui.global::<Desk>().get_level() as usize;
        let dpi = self.mouse.borrow().snap(dpi);
        self.draft(ui, "DPI", |c| c.levels[level] = dpi);
    }

    pub fn start_here(&self, ui: &DeskWindow) {
        let level = ui.global::<Desk>().get_level() as usize;
        self.draft(ui, "start level", |c| c.start = level);
    }

    pub fn shift_here(&self, ui: &DeskWindow) {
        let level = ui.global::<Desk>().get_level() as usize;
        self.draft(ui, "shift level", |c| c.shift = level);
    }

    pub fn rate_picked(&self, ui: &DeskWindow, n: i32) {
        if let Some(rate) = ui.global::<Desk>().get_rates().row_data(n as usize).and_then(|r| r.parse().ok()) {
            self.draft(ui, "polling rate", |c| c.rate = rate);
        }
    }

    /// PERMANENT, and only from the Save to mouse button.
    pub fn mouse_save(&self, ui: &DeskWindow) {
        let job = {
            let mouse = &mut *self.mouse.borrow_mut();
            let (Some(was), Some(now), false) = (&mouse.base, &mouse.draft, mouse.saving) else { return };
            (mouse.saving, mouse.failed) = (true, None);
            Job::Store(was.clone(), now.clone())
        };
        self.send(job);
        self.show(ui);
    }

    /// PERMANENT, and only from its own button.
    pub fn mouse_put_back(&self, ui: &DeskWindow) {
        let copy = {
            let mouse = &mut *self.mouse.borrow_mut();
            let (Some(copy), false) = (mouse.copy.clone(), mouse.saving) else { return };
            (mouse.saving, mouse.failed) = (true, None);
            copy
        };
        self.send(Job::PutBack(copy));
        self.show(ui);
    }

    /// The mouse was looked at, and its memory too the first time.
    pub fn mouse_read(&self, ui: &DeskWindow, state: Result<MouseState>, memory: Option<Result<Choices>>) {
        {
            let mouse = &mut *self.mouse.borrow_mut();
            mouse.state = Some(state);
            match memory {
                None => {}
                Some(Ok(now)) => {
                    if mouse.test.as_ref().is_some_and(|test| test.assignments != now.buttons) { mouse.test = None; }
                    // The first time, open on the level the mouse is on.
                    if mouse.base.is_none() {
                        ui.global::<Desk>().set_level(now.start.min(LEVELS - 1) as i32);
                    }
                    // What he's still changing stays his.
                    if mouse.draft == mouse.base {
                        mouse.draft = Some(now.clone());
                    }
                    mouse.base = Some(now);
                }
                Some(Err(e)) if mouse.base.is_none() => mouse.state = Some(Err(e)),
                Some(Err(_)) => {}
            }
        }
        self.show(ui);
    }

    /// A save or a put back ended. With it comes what the memory says now.
    pub fn mouse_stored(&self, ui: &DeskWindow, put_back: bool, done: Result<Stored>, memory: Option<Choices>) {
        {
            let mouse = &mut *self.mouse.borrow_mut();
            mouse.saving = false;
            match done {
                Ok(stored) => {
                    mouse.copy = (!put_back).then_some(stored.copy);
                    if memory.is_some() {
                        (mouse.base, mouse.draft) = (memory.clone(), memory);
                    }
                    mouse.stored = true;
                }
                Err(e) => mouse.failed = Some(capital(&e.to_string()) + "."),
            }
        }
        message(ui, "", false);
        self.show(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_he_presses_can_be_stored() {
        for (heard, name) in [("s", "s"), ("S", "s"), ("%", "5"), ("?", "slash"), (" ", "space"), ("\u{F704}", "f1")] {
            assert_eq!(key_name(heard).as_deref(), Some(name));
            assert!(Action::parse(name).is_ok());
        }
        assert_eq!(key_name("\u{10}"), None, "Shift on its own");
    }
}
