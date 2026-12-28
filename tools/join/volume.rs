//! Fills the volume section of the tray panel, and passes on what he does there. Desk Control and the test program both
//! include this file, so what's tested is what runs. It needs `crate::DeskWindow` to use ui/volume.slint.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use desk_tools::Log;
use desk_tools::program::{self, Picture};
use desk_tools::sound::{Ask, Now, Output, Sound, WINDOWS};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};

use crate::{DeskWindow, Volume, VolumeRow};

thread_local! {
    static STATE: RefCell<Option<Rc<Volumes>>> = const { RefCell::new(None) };
}

pub struct Volumes {
    ui: slint::Weak<DeskWindow>,
    ask: Box<dyn Fn(Ask)>,
    rows: Rc<VecModel<VolumeRow>>,
    now: RefCell<Now>,
    /// Each app's own picture. It keeps its colours when the app is muted: the row says so, and the picture is dimmed.
    icons: RefCell<HashMap<String, Image>>,
    /// What's being dragged. Until it's let go, no row moves or goes away, or the drag would carry on with another app.
    held: RefCell<Option<Held>>,
    /// What to do each time the panel has changed. It may have to be taller.
    after: RefCell<Option<Rc<dyn Fn()>>>,
}

struct Held {
    key: String,
    at: f32,
    /// What Windows said meanwhile.
    next: Option<Now>,
}

/// Show what's playing for as long as the answer is kept. Dropping it stops everything.
pub fn start(ui: &DeskWindow, log: Log) -> (Sound, Rc<Volumes>) {
    // The panel's picture of an app is 22 of its 14ths, on this screen.
    let size = (22.0 * ui.window().scale_factor()).round().max(16.0) as usize;
    let (window, mut seen) = (ui.as_weak(), HashMap::new());
    let sound = Sound::start(log, move |now| {
        let mut new = vec![];
        for app in &now.apps {
            if let (Some(path), false) = (&app.program, seen.contains_key(&app.key)) {
                seen.insert(app.key.clone(), ());
                if let Some(picture) = program::picture(path, 0, size) {
                    new.push((app.key.clone(), picture));
                }
            }
        }
        let _ = window.upgrade_in_event_loop(move |_| {
            if let Some(v) = STATE.with(|s| s.borrow().clone()) {
                v.pictures(new);
                v.show(now);
            }
        });
    });
    // Its first answer waits for this thread, so the panel is always wired before it comes.
    let volumes = connect(ui, sound.asker());
    (sound, volumes)
}

/// Wire the buttons. `ask` gets everything he does.
pub fn connect(ui: &DeskWindow, ask: impl Fn(Ask) + 'static) -> Rc<Volumes> {
    let rows = Rc::new(VecModel::default());
    let v = Rc::new(Volumes { ui: ui.as_weak(), ask: Box::new(ask), rows: rows.clone(), now: Default::default(), icons: Default::default(), held: Default::default(), after: Default::default() });
    STATE.with(|s| *s.borrow_mut() = Some(v.clone()));
    let volume = ui.global::<Volume>();
    volume.set_apps(ModelRc::from(rows));
    macro_rules! on {
        ($set:ident, |$v:ident $(, $arg:ident)*| $body:expr) => {{
            let $v = v.clone();
            volume.$set(move |$($arg),*| $body);
        }};
    }
    on!(on_held, |v, key| v.hold(&key));
    on!(on_moved, |v, _key, to| v.drag(to));
    on!(on_let_go, |v| v.let_go());
    on!(on_mute, |v, key| v.mute(&key));
    on!(on_choose, |v, key| v.choose(&key));
    on!(on_picked, |v, n| v.picked(n));
    on!(on_close, |v| v.close());
    v
}

fn app(key: &str) -> Option<String> {
    (!key.is_empty()).then(|| key.to_string())
}

impl Volumes {
    pub fn pictures(&self, new: Vec<(String, Picture)>) {
        self.icons.borrow_mut().extend(new.into_iter().map(|(key, p)| (key, image(&p))));
    }

    /// What Windows says now.
    pub fn show(&self, now: Now) {
        if let Some(held) = self.held.borrow_mut().as_mut() {
            held.next = Some(now);
            return;
        }
        *self.now.borrow_mut() = now;
        self.draw();
    }

    pub fn after_drawing(&self, what: Rc<dyn Fn()>) {
        *self.after.borrow_mut() = Some(what);
    }

    /// Whether Windows has said what's playing yet.
    pub fn has_drawn(&self) -> bool {
        self.ui.upgrade().is_some_and(|ui| ui.global::<Volume>().get_ready())
    }

    fn draw(&self) {
        self.fill();
        let after = self.after.borrow().clone();
        after.iter().for_each(|f| f());
    }

    fn fill(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (volume, now) = (ui.global::<Volume>(), self.now.borrow());
        let place = |id: Option<&String>| now.outputs.iter().find(|o| Some(&o.id) == id).map(|o| o.short().to_string()).unwrap_or_default();
        volume.set_everything(VolumeRow {
            name: "Everything".into(),
            note: match (now.output.is_some(), now.muted) {
                (false, _) if now.wrong.is_some() || !now.outputs.is_empty() => "Unavailable",
                (false, _) => "Nothing to play on",
                (_, true) => "Muted",
                _ => "",
            }.into(),
            volume: now.volume,
            muted: now.muted,
            place: place(now.output.as_ref()).into(),
            can_move: now.can_move_all && now.outputs.len() > 1,
            ..Default::default()
        });
        volume.set_has_output(now.output.is_some());
        let icons = self.icons.borrow();
        let rows = now.apps.iter().map(|a| {
            let icon = icons.get(&a.key);
            VolumeRow {
                key: a.key.as_str().into(),
                name: a.name.as_str().into(),
                note: match (a.stayed, a.muted) {
                    (true, _) => "Has its own setting".into(),
                    (_, true) => "Muted".into(),
                    _ => SharedString::new(),
                },
                icon: icon.cloned().unwrap_or_default(),
                has_icon: icon.is_some(),
                volume: a.volume,
                muted: a.muted,
                place: place(Some(&a.on)).into(),
                can_move: now.can_move_app && a.key != WINDOWS && now.outputs.len() > 1,
            }
        });
        refresh(&self.rows, rows.collect());
        volume.set_wrong(now.wrong.clone().unwrap_or_default().into());
        volume.set_ready(true);
        // The list of outputs, if it's open: an app that quit closes it, and an output that came or went changes it.
        let key = volume.get_choosing_for();
        drop(icons);
        if volume.get_choosing() {
            if key.is_empty() || now.apps.iter().any(|a| a.key == key.as_str()) {
                self.fill_choices(&volume, &now, &key);
            } else {
                volume.set_choosing(false);
            }
        }
    }

    fn fill_choices(&self, volume: &Volume, now: &Now, key: &str) {
        let mut choices: Vec<SharedString> = now.outputs.iter().map(|o| o.name.as_str().into()).collect();
        let at = |id: Option<&String>| now.outputs.iter().position(|o| Some(&o.id) == id).map(|n| n as i32);
        let chosen = match now.apps.iter().find(|a| a.key == key) {
            None => at(now.output.as_ref()).unwrap_or(-1),
            Some(a) => {
                let everything = now.outputs.iter().find(|o| Some(&o.id) == now.output.as_ref()).map(Output::short).unwrap_or_default();
                choices.insert(0, format!("Same as everything, {}", in_a_sentence(everything)).into());
                // One he picked that isn't plugged in now: Windows uses the usual one until it's back.
                a.own.as_ref().map_or(0, |id| at(Some(id)).map_or(-1, |n| n + 1))
            }
        };
        volume.set_choices(ModelRc::new(VecModel::from(choices)));
        volume.set_chosen(chosen);
    }

    fn hold(&self, key: &str) {
        let now = self.now.borrow();
        let at = if key.is_empty() { Some(now.volume) } else { now.apps.iter().find(|a| a.key == key).map(|a| a.volume) };
        *self.held.borrow_mut() = Some(Held { key: key.to_string(), at: at.unwrap_or(0.0), next: None });
    }

    fn drag(&self, to: f32) {
        // Whole steps, the same as the number beside it.
        let to = (to.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        let key = {
            let mut held = self.held.borrow_mut();
            let Some(held) = held.as_mut().filter(|h| h.at != to) else { return };
            held.at = to;
            held.key.clone()
        };
        self.change(&key, |v, _| *v = to);
        (self.ask)(Ask::Volume(app(&key), to));
    }

    fn let_go(&self) {
        let Some(held) = self.held.take() else { return };
        // Keep the measured level. Any later move still in flight will get its own reply.
        if let Some(now) = held.next {
            *self.now.borrow_mut() = now;
        }
        self.draw();
    }

    fn mute(&self, key: &str) {
        let mut on = false;
        self.change(key, |_, muted| {
            *muted = !*muted;
            on = *muted;
        });
        (self.ask)(Ask::Mute(app(key), on));
    }

    /// Show it at once. Windows answers a moment later, and that's what stays.
    fn change(&self, key: &str, what: impl FnOnce(&mut f32, &mut bool)) {
        {
            let mut now = self.now.borrow_mut();
            let now = &mut *now;
            now.wrong = None;
            if key.is_empty() {
                what(&mut now.volume, &mut now.muted);
            } else if let Some(a) = now.apps.iter_mut().find(|a| a.key == key) {
                what(&mut a.volume, &mut a.muted);
            }
        }
        self.draw();
    }

    fn choose(&self, key: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        let volume = ui.global::<Volume>();
        if volume.get_choosing() && volume.get_choosing_for() == key {
            return self.close();
        }
        self.fill_choices(&volume, &self.now.borrow(), key);
        volume.set_choosing_for(key.into());
        volume.set_choosing(true);
    }

    fn picked(&self, n: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let volume = ui.global::<Volume>();
        let (key, was) = (volume.get_choosing_for(), volume.get_chosen());
        self.close();
        if n == was {
            return;
        }
        let output = |n: i32| self.now.borrow().outputs.get(usize::try_from(n).ok()?).map(|o| o.id.clone());
        match (app(&key), n) {
            (None, n) => {
                if let Some(id) = output(n) {
                    (self.ask)(Ask::MoveAll(id));
                }
            }
            (Some(app), 0) => (self.ask)(Ask::MoveApp(app, None)),
            (Some(app), n) => {
                if let Some(id) = output(n - 1) {
                    (self.ask)(Ask::MoveApp(app, Some(id)));
                }
            }
        }
    }

    fn close(&self) {
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Volume>().set_choosing(false);
        }
    }
}

/// "Speakers" as it goes in the middle of a sentence. A name in capitals stays as it is.
fn in_a_sentence(name: &str) -> String {
    let mut letters = name.chars();
    match (letters.next(), letters.clone().next()) {
        (Some(first), Some(second)) if second.is_lowercase() => first.to_lowercase().chain(letters).collect(),
        _ => name.to_string(),
    }
}

fn image(p: &Picture) -> Image {
    Image::from_rgba8_premultiplied(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&p.rgba, p.size as u32, p.size as u32))
}

/// Change only the rows that differ, so the one under the pointer is never made again.
fn refresh<T: Clone + PartialEq + 'static>(model: &VecModel<T>, now: Vec<T>) {
    while model.row_count() > now.len() {
        model.remove(model.row_count() - 1);
    }
    for (i, one) in now.into_iter().enumerate() {
        match model.row_data(i) {
            None => model.push(one),
            Some(was) if was != one => model.set_row_data(i, one),
            Some(_) => {}
        }
    }
}
