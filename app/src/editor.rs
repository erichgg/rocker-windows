//! What the window's controls show, and what each one does. Everything on screen is worked out from the
//! lights, the settings, and the mouse's draft, so the controls can never say something the desk doesn't.

use std::cell::{Cell, RefCell};
use crate::changes::Sender;

use desk_control::aura::Order;
use desk_control::error::{Error, Result};
use desk_control::live::{Event, Live, Shown};
use desk_control::keys::{Painting, group, keys};
use desk_control::look::{Colour, Direction, Effect, Light, LightId, Look, LookFile, Speed, build_effect};
use desk_control::onboard::Choices;
use desk_control::settings::Settings;
use desk_control::tune::Tune;
use desk_control::undo::Undo;
use slint::{Color, ComponentHandle, Image, Model, Weak};

use crate::mouse_tab::MouseTab;
#[path = "theme_tab.rs"]
mod theme_tab;
use crate::rows::{self, capital, model, refresh};
use crate::scene::{DESK, KEYS, Scene, Showing, View};
use crate::{Choice, Desk, DeskWindow, Device, Job, message};

fn light_failure(id: LightId, error: &Error) -> String {
    let name = match id {
        LightId::Keyboard => "keyboard",
        LightId::Mousemat => "mousemat",
        LightId::Board => "motherboard",
        LightId::Ram => "memory lights",
    };
    match error {
        Error::Timeout(_) => format!("The {name} didn’t respond"),
        Error::NotFound(_) => format!("Couldn’t find the {name}"),
        _ => format!("{} lights didn’t change", rows::kind(id)),
    }
}

#[test]
fn light_codes_stay_in_the_log() {
    for (id, device) in [(LightId::Keyboard, "keyboard"), (LightId::Mousemat, "mousemat"),
                         (LightId::Board, "motherboard"), (LightId::Ram, "memory lights")] {
        assert_eq!(light_failure(id, &Error::Timeout("command 0f/02".into())), format!("The {device} didn’t respond"));
    }
}

/// What the window knows about one light.
pub struct LightView {
    pub id: LightId,
    /// None until it's been read once.
    pub state: Option<Result<Shown>>,
    /// A change is on its way to it, so what it said before that doesn't count.
    pub pending: bool,
}

impl LightView {
    pub fn light(&self) -> Option<&Light> {
        self.state.as_ref()?.as_ref().ok()?.light.as_ref()
    }

    pub fn gone(&self) -> bool {
        matches!(self.state, Some(Err(Error::NotFound(_))))
    }
}

/// The drawing of the desk, painted when the window asks for it.
#[derive(Default)]
struct Picture {
    scene: Option<Scene>,
    showing: Showing,
    mouse: Option<(usize, Image)>,
    /// The two screens on the flat desk, and how wide each was made.
    #[cfg(feature = "jobs")]
    glass: [Option<(usize, Image)>; 2],
}

/// What each control was last at for one light, so trying another effect doesn't lose his colours.
#[derive(Debug, Clone)]
struct Dials {
    colours: [Colour; 2],
    count: usize,
    direction: Direction,
    speed: Speed,
    time: u8,
    painting: Option<Painting>,
}

impl Dials {
    fn learn(&mut self, effect: &Effect) {
        match effect {
            Effect::Solid(c) => self.colours[0] = *c,
            Effect::Breathing(cs) | Effect::Starlight(cs, _) => {
                if let Effect::Starlight(_, s) = effect {
                    self.speed = *s;
                }
                self.count = cs.len();
                self.colours.iter_mut().zip(cs).for_each(|(d, c)| *d = *c);
            }
            Effect::Reactive { colour, time } => (self.colours[0], self.time) = (*colour, *time),
            Effect::Wave(d, s) | Effect::Wheel(d, s) => (self.direction, self.speed) = (*d, *s),
            Effect::Painted(p) => self.painting = Some(p.clone()),
            Effect::Off | Effect::Spectrum => {}
        }
    }

    fn effect(&self, id: LightId, name: &str) -> Effect {
        if name == "painted" {
            return Effect::Painted(self.painting.clone().unwrap_or_else(|| Painting::all(self.colours[0])));
        }
        let colours = match name {
            "solid" | "reactive" => &self.colours[..1],
            "breathing" if id.only_one_colour() => &self.colours[..1],
            "breathing" | "starlight" => &self.colours[..self.count],
            _ => &[],
        };
        let direction = matches!(name, "wave" | "wheel").then_some(self.direction);
        let speed = matches!(name, "wave" | "wheel" | "starlight").then_some(self.speed);
        let time = (name == "reactive").then_some(self.time);
        build_effect(name, colours, direction, time, speed).unwrap_or(Effect::Solid(self.colours[0]))
    }
}

/// Everything Undo can put back.
#[derive(Debug, Clone, PartialEq)]
struct Snap {
    origin: UndoOrigin,
    lights: Look,
    settings: Settings,
    mouse: Option<Choices>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum UndoOrigin {
    Settings,
    Page(i32),
}

fn undo_origin(ui: &DeskWindow) -> UndoOrigin {
    let desk = ui.global::<Desk>();
    if desk.get_panel() == "setup" {
        UndoOrigin::Settings
    } else {
        UndoOrigin::Page(desk.get_top())
    }
}

/// One chosen light: on or off, and what it's doing or would go back to.
struct Doing {
    id: LightId,
    on: bool,
    light: Light,
}

pub struct Editor {
    pub ui: Weak<DeskWindow>,
    pub live: Live,
    jobs: Sender<Job>,
    settings: RefCell<Settings>,
    lights: RefCell<Vec<LightView>>,
    dials: RefCell<[Dials; 4]>,
    /// The lights Windows is painting itself.
    held: RefCell<Vec<LightId>>,
    /// The memory's colour in the settings file, as far as this window knows. Only another one there is news from the tray.
    filed: RefCell<Option<Light>>,
    /// How many changes to the settings have been sent off, so an older file never overwrites a newer one here.
    edits: Cell<u64>,
    pub mouse: RefCell<MouseTab>,
    undo: RefCell<Undo<Snap>>,
    /// What the windows are wearing.
    theme: RefCell<rocker_theme::Chosen>,
    /// How things were when he took hold of a slider or the colour field.
    hold: RefCell<Option<Snap>>,
    /// The place he pointed at for a colour. White is the same colour all along the bottom edge.
    aim: Cell<Option<(Colour, f32, f32)>>,
    picture: RefCell<Picture>,
    /// What the Theme page was last filled from, and whether that was dark.
    theme_shown: RefCell<Option<(rocker_theme::Chosen, bool)>>,
    /// The place he pointed at for one of the theme's colours, and how dark that colour stays while he drags.
    theme_aim: Cell<Option<(rocker_theme::Rgb, f32, f32)>>,
    theme_value: Cell<f32>,
}

fn slot(id: LightId) -> usize {
    LightId::ALL.iter().position(|i| *i == id).expect("every light is in the list")
}

/// The light on this tab. The mouse kept its place, 4, when the memory came.
fn on_tab(n: i32) -> Option<LightId> {
    match n {
        1..=3 => Some(LightId::ALL[n as usize - 1]),
        5 => Some(LightId::Ram),
        _ => None,
    }
}

/// The one value they all have, if they agree.
fn shared<T: PartialEq>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let first = values.next()?;
    values.all(|v| v == first).then_some(first)
}

fn colours(e: &Effect) -> &[Colour] {
    match e {
        Effect::Solid(c) | Effect::Reactive { colour: c, .. } => std::slice::from_ref(c),
        Effect::Breathing(cs) | Effect::Starlight(cs, _) => cs,
        Effect::Off | Effect::Wave(..) | Effect::Wheel(..) | Effect::Spectrum | Effect::Painted(_) => &[],
    }
}

impl Editor {
    pub fn new(ui: Weak<DeskWindow>, live: Live, jobs: Sender<Job>, settings: Settings) -> Editor {
        let on = settings.lights_on();
        let white = Colour(0xFF, 0xFF, 0xFF);
        let mut dials: [Dials; 4] = std::array::from_fn(|_| Dials {
            colours: [white, Colour(0x7B, 0x3D, 0xFF)],
            count: 1,
            direction: Direction::Right,
            speed: Speed::Normal,
            time: 2,
            painting: None,
        });
        for (id, d) in LightId::ALL.into_iter().zip(&mut dials) {
            [on.get(id), settings.last.get(id)].into_iter().flatten().for_each(|l| d.learn(&l.effect));
        }
        Editor {
            ui,
            live,
            jobs,
            theme: RefCell::new(settings.theme.clone()),
            filed: RefCell::new(settings.last.get(LightId::Ram).cloned()),
            settings: RefCell::new(settings),
            lights: RefCell::new(LightId::ALL.map(|id| LightView { id, state: None, pending: false }).into()),
            dials: RefCell::new(dials),
            held: RefCell::default(),
            edits: Cell::new(0),
            mouse: RefCell::default(),
            undo: RefCell::default(),
            hold: RefCell::default(),
            aim: Cell::new(None),
            picture: RefCell::default(),
            theme_shown: RefCell::default(),
            theme_aim: Cell::new(None),
            theme_value: Cell::new(1.0),
        }
    }

    pub fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    /// Change the settings here at once, and in the file soon after.
    fn edit(&self, note: Option<String>, edit: impl Fn(&mut Settings) + Send + 'static) {
        edit(&mut self.settings.borrow_mut());
        self.edits.set(self.edits.get() + 1);
        self.send(Job::Edit(Box::new(edit), note));
    }

    // ---- undo ----

    fn snap(&self) -> Snap {
        let settings = self.settings.borrow().choices();
        let origin = self.ui.upgrade().map_or(UndoOrigin::Page(0), |ui| undo_origin(&ui));
        Snap { origin, lights: self.look_now(), settings, mouse: self.mouse.borrow().draft.clone() }
    }

    /// One finished change, with the name Undo gives it.
    pub fn commit(&self, ui: &DeskWindow, what: &str, change: impl FnOnce()) {
        let before = self.snap();
        change();
        self.undo.borrow_mut().changed(what, before, &self.snap());
        self.show(ui);
    }

    pub fn take_hold(&self) {
        *self.hold.borrow_mut() = Some(self.snap());
    }

    pub fn let_go(&self, ui: &DeskWindow, what: &str) {
        let Some(before) = self.hold.take() else { return };
        self.undo.borrow_mut().changed(what, before, &self.snap());
        match what {
            "colour" => self.used(ui),
            "colour match" => {
                let (id, settings) = (self.matching(ui), self.settings.borrow().clone());
                let tune = settings.setup(id).tune;
                self.edit(None, move |s| s.set_tune(id, tune));
            }
            _ => {}
        }
        self.show(ui);
    }

    pub fn undo(&self, ui: &DeskWindow) {
        // Only Lights and mouse shows the named Undo button. Elsewhere,
        // Ctrl+Z may undo a local edit, never one made on a different page.
        let here = undo_origin(ui);
        if here != UndoOrigin::Page(0) && self.undo.borrow().peek().is_some_and(|was| was.origin != here) {
            return;
        }
        let Some(was) = self.undo.borrow_mut().take() else { return };
        let desk = ui.global::<Desk>();
        desk.set_naming(-1);
        let before = self.settings.borrow().clone();
        let settings = was.settings;
        self.edit(None, move |s| s.put_back_choices(&settings));
        for id in LightId::ALL {
            let setup = self.settings.borrow().setup(id);
            if setup != before.setup(id) {
                self.live.set_setup(id, setup);
            }
        }
        let now = self.look_now();
        let lights = LightId::ALL.into_iter().filter_map(|id| Some((id, was.lights.get(id).filter(|l| now.get(id) != Some(l))?.clone())));
        self.give(ui, &lights.collect::<Vec<_>>());
        if let Some(draft) = was.mouse {
            self.mouse.borrow_mut().change(|c| *c = draft);
        }
        self.show(ui);
    }

    // ---- the lights that are chosen ----

    /// What's on now, not what the controls happen to show.
    fn look_now(&self) -> Look {
        let mut look = Look::default();
        self.lights.borrow().iter().for_each(|v| look.set(v.id, self.shown_or_asked(v)));
        look
    }

    /// The lights his next change is for: one, or every one that's plugged in. Memory that failed last time is one of them.
    fn chosen(&self, desk: &Desk) -> Vec<LightId> {
        match desk.get_selected() {
            0 => self.lights.borrow().iter().filter(|v| !v.gone() && (v.id != LightId::Ram || v.state.is_some())).map(|v| v.id).collect(),
            n => on_tab(n).into_iter().collect(),
        }
    }

    /// The last thing the memory was sent didn't work, or it waits for a game. So nobody knows what it shows.
    fn unknown(&self, id: LightId) -> bool {
        id == LightId::Ram && matches!(self.lights.borrow()[slot(id)].state, Some(Err(_)))
    }

    /// The memory answers, and nobody has seen its colour, as with a helper from before it could be looked at. So it may be lit.
    fn unseen(&self, id: LightId) -> bool {
        id == LightId::Ram && matches!(self.lights.borrow()[slot(id)].state, Some(Ok(Shown { light: None, .. })))
    }

    /// What a light shows, or for a memory nobody can look at, what he last asked for. Its own words still say it wasn't seen. Without
    /// this it counts as off: Undo and a saved look leave it out, and the brightness slider makes a colour up for it.
    fn shown_or_asked(&self, v: &LightView) -> Option<Light> {
        match &v.state {
            Some(Ok(Shown { light: None, .. })) if v.id == LightId::Ram => self.settings.borrow().last.ram.clone(),
            _ => v.light().cloned(),
        }
    }

    /// What the memory's own page says while nobody knows what the sticks show. Empty when it's known. What he last asked for isn't
    /// what they show: the helper may have refused it, and then the page would call a refused colour set.
    fn unsure(&self, desk: &Desk) -> &'static str {
        if on_tab(desk.get_selected()) != Some(LightId::Ram) {
            return "";
        }
        match &self.lights.borrow()[slot(LightId::Ram)].state {
            Some(Ok(Shown { light: None, note: Some(why), .. })) if why == desk_control::live::LAST_FAILED => "The last change may not have reached the sticks.",
            Some(Ok(Shown { light: None, note: Some(_), .. })) => "The sticks show mixed or unknown lighting.",
            Some(Ok(Shown { light: None, .. })) => "This page doesn’t know the sticks’ colour yet.",
            _ => "",
        }
    }

    fn doing(&self, desk: &Desk) -> Vec<Doing> {
        let back = self.settings.borrow().lights_on();
        let lights = self.lights.borrow();
        let one = |id: LightId| {
            let now = self.shown_or_asked(&lights[slot(id)]);
            let now = now.as_ref();
            let on = now.is_some_and(|l| l.effect != Effect::Off);
            let was = back.get(id).cloned().expect("switching on has an answer for every light");
            let mut light = if on { now.cloned().expect("it's on") } else { was };
            light.brightness = light.brightness.or(now.and_then(|l| l.brightness)).or(Some(100));
            Doing { id, on, light }
        };
        self.chosen(desk).into_iter().map(one).collect()
    }

    /// Effects to offer: what the chosen device has, or for the whole desk, what more than one has.
    fn effects(&self, desk: &Desk) -> Vec<&'static str> {
        let (chosen, need) = match on_tab(desk.get_selected()) {
            Some(id) => (vec![id], 1),
            None => (LightId::ALL.to_vec(), 2),
        };
        // The order they're drawn in on the approved design: the keyboard's eight, or the four the others share.
        let names = match chosen[..] {
            [LightId::Keyboard] => ["solid", "breathing", "wave", "wheel", "spectrum", "starlight", "reactive", "painted"],
            _ => ["solid", "breathing", "spectrum", "wave", "wheel", "starlight", "reactive", "painted"],
        };
        names.into_iter().filter(|e| chosen.iter().filter(|id| self.offers(**id, e)).count() >= need).collect()
    }

    fn offers(&self, id: LightId, effect: &str) -> bool {
        id.effects().contains(&effect) && (self.settings.borrow().try_effects || !id.untried().contains(&effect))
    }

    /// The effect they share. A light that can't do it doesn't count, as long as it's one plain colour.
    fn effect_shown(&self, desk: &Desk, doing: &[Doing]) -> &'static str {
        let plain = |d: &Doing| matches!(d.light.effect, Effect::Solid(_));
        if !doing.is_empty() && doing.iter().all(plain) {
            return "solid";
        }
        let shown = |e: &&'static str| {
            // The board takes a whole-desk effect before it's offered alone, so what it's doing counts first.
            let does = |d: &Doing| d.light.effect.name() == *e;
            doing.iter().any(does) && doing.iter().all(|d| does(d) || !self.offers(d.id, e) && plain(d))
        };
        self.effects(desk).into_iter().find(shown).unwrap_or("")
    }

    /// Send lights something new, and show it at once.
    fn give(&self, ui: &DeskWindow, wanted: &[(LightId, Light)]) {
        let mut cannot = Vec::new();
        for (id, light) in wanted {
            if !self.live.set(*id, light) {
                cannot.push((rows::kind(*id).to_lowercase(), light.effect.name()));
                continue;
            }
            self.dials.borrow_mut()[slot(*id)].learn(&light.effect);
            let view = &mut self.lights.borrow_mut()[slot(*id)];
            if let Some(Ok(shown)) = &mut view.state {
                let brightness = light.brightness.or(shown.light.as_ref().and_then(|l| l.brightness)).or(id.start_brightness());
                let light = Light { effect: light.effect.clone(), brightness };
                self.settings.borrow_mut().now_showing(*id, light.clone());
                (shown.light, shown.note, view.pending) = (Some(light), None, true);
            }
        }
        let text = match cannot.first() {
            None => String::new(),
            Some((_, effect)) => {
                let names: Vec<&str> = cannot.iter().map(|(n, _)| n.as_str()).collect();
                format!("The {} can't do {effect}, so {} left alone", names.join(" and "), if names.len() == 1 { "it was" } else { "they were" })
            }
        };
        message(ui, &text, false);
    }

    pub fn power(&self, ui: &DeskWindow) {
        let desk = ui.global::<Desk>();
        let doing = self.doing(&desk);
        // The switch says what the lights that were seen are doing, so a press goes by those too.
        let on = !doing.iter().any(|d| d.on && !self.unseen(d.id));
        self.commit(ui, if on { "lights on" } else { "lights off" }, || {
            let lights: Vec<_> = match on {
                true => doing.into_iter().map(|d| (d.id, d.light)).collect(),
                false => doing.into_iter().filter(|d| d.on || self.unknown(d.id) || self.unseen(d.id)).map(|d| (d.id, Light { effect: Effect::Off, brightness: None })).collect(),
            };
            // What to go back to goes in the file first, because the newest colour may not be there yet.
            let last = self.settings.borrow().last.clone();
            self.edit(None, move |s| s.last = Look { ram: s.last.ram.clone(), ..last.clone() });
            self.give(ui, &lights);
        });
    }

    pub fn effect_picked(&self, ui: &DeskWindow, name: &str) {
        let chosen = self.chosen(&ui.global::<Desk>()).into_iter().filter(|&id| id != LightId::Ram || self.offers(id, name)).collect::<Vec<_>>();
        self.commit(ui, "effect", || self.redo(ui, &chosen, |_| Some(name.to_string())));
    }

    /// Give lights the effect named for each, made from their own dials.
    fn redo(&self, ui: &DeskWindow, ids: &[LightId], name: impl Fn(LightId) -> Option<String>) {
        let dials = self.dials.borrow().clone();
        let light = |id: LightId| Some((id, Light { effect: dials[slot(id)].effect(id, &name(id)?), brightness: None }));
        self.give(ui, &ids.iter().filter_map(|id| light(*id)).collect::<Vec<_>>());
    }

    /// Turn a dial on the lights whose effect it belongs to.
    fn turn(&self, ui: &DeskWindow, what: &str, effects: &[&str], turn: impl Fn(&mut Dials)) {
        let doing = self.doing(&ui.global::<Desk>());
        let has: Vec<_> = doing.iter().map(|d| (d.id, d.light.effect.name())).filter(|(_, e)| effects.contains(e)).collect();
        let ids: Vec<LightId> = has.iter().map(|(id, _)| *id).collect();
        self.commit(ui, what, || {
            ids.iter().for_each(|id| turn(&mut self.dials.borrow_mut()[slot(*id)]));
            self.redo(ui, &ids, |id| has.iter().find(|(i, _)| *i == id).map(|(_, e)| e.to_string()));
        });
    }

    pub fn count_picked(&self, ui: &DeskWindow, n: i32) {
        ui.global::<Desk>().set_slot(0);
        self.turn(ui, "colours", &["breathing", "starlight"], |d| d.count = n.clamp(0, 2) as usize);
    }

    /// Slow, normal, or fast. For reactive, the keyboard's numbers say how long a key takes to fade.
    pub fn speed_picked(&self, ui: &DeskWindow, n: i32) {
        let n = n.clamp(0, 2) as usize;
        self.turn(ui, "speed", &["wave", "wheel", "starlight", "reactive"], |d| (d.speed, d.time) = (Speed::ALL[n], 3 - n as u8));
    }

    pub fn direction_picked(&self, ui: &DeskWindow, n: i32) {
        self.turn(ui, "direction", &["wave", "wheel"], |d| d.direction = if n == 0 { Direction::Left } else { Direction::Right });
    }

    /// A colour for every chosen light. One that was running through them all becomes that one colour.
    fn colour(&self, ui: &DeskWindow, c: Colour) {
        let desk = ui.global::<Desk>();
        let place = desk.get_slot() as usize;
        let doing: Vec<Doing> = self.doing(&desk).into_iter().filter(|d| place == 0 || colours(&d.light.effect).len() > place).collect();
        doing.iter().for_each(|d| self.dials.borrow_mut()[slot(d.id)].colours[place] = c);
        if desk.get_can_paint() {
            return desk.set_erasing(false); // it's for the next key he paints
        }
        let name = |id: LightId| {
            let now = &doing.iter().find(|d| d.id == id)?.light.effect;
            Some(if colours(now).is_empty() { "solid" } else { now.name() }.to_string())
        };
        self.redo(ui, &doing.iter().map(|d| d.id).collect::<Vec<_>>(), name);
    }

    /// He pressed the picture of the keyboard here, in millimetres from its corner.
    pub fn paint_at(&self, ui: &DeskWindow, x: f32, y: f32) {
        let hit = keys().iter().position(|k| (k.x..k.x + k.w).contains(&x) && (k.y..k.y + k.h).contains(&y));
        if let Some(i) = hit {
            self.paint_keys(ui, &[i]);
        }
    }

    /// He painted this key from the keyboard. Each press is one step to undo.
    pub fn paint_key(&self, ui: &DeskWindow, key: i32) {
        if let Some(i) = usize::try_from(key).ok().filter(|&i| i < keys().len()) {
            self.commit(ui, "painting", || self.paint_keys(ui, &[i]));
        }
    }

    pub fn paint_group(&self, ui: &DeskWindow, name: &str) {
        self.commit(ui, "painting", || self.paint_keys(ui, &group(name)));
    }

    fn paint_keys(&self, ui: &DeskWindow, which: &[usize]) {
        let place = slot(LightId::Keyboard);
        {
            let dials = &mut self.dials.borrow_mut()[place];
            let c = Some(dials.colours[0]).filter(|_| !ui.global::<Desk>().get_erasing());
            let painting = dials.painting.get_or_insert_default();
            if which.iter().all(|&i| painting.get(i) == c) {
                return; // still on the same key
            }
            painting.set(which, c);
        }
        self.redo(ui, &[LightId::Keyboard], |_| Some("painted".into()));
        self.show(ui);
    }

    pub fn colour_moved(&self, ui: &DeskWindow, hue: f32, sat: f32) {
        let c = Color::from_hsva(hue, sat, 1.0, 1.0);
        let c = Colour(c.red(), c.green(), c.blue());
        self.aim.set(Some((c, hue, sat)));
        self.colour(ui, c);
        self.show(ui);
    }

    pub fn colour_used(&self, ui: &DeskWindow, hex: &str) {
        if let Ok(c) = Colour::parse(hex) {
            self.commit(ui, "colour", || self.colour(ui, c));
        }
    }

    pub fn hex_entered(&self, ui: &DeskWindow, text: &str) {
        let desk = ui.global::<Desk>();
        if text.trim().is_empty() || desk.get_hex() == text {
            return;
        }
        match Colour::parse(text.trim()) {
            Ok(c) => {
                self.commit(ui, "colour", || self.colour(ui, c));
                self.used(ui);
                self.show(ui);
            }
            Err(e) => message(ui, &capital(&e.to_string()), true),
        }
    }

    /// The colour the picker is on, when they agree on one.
    fn picked(&self, desk: &Desk) -> Option<Colour> {
        Colour::parse(&desk.get_hex()).ok().filter(|_| !desk.get_no_colour())
    }

    /// He's finished picking, so keep the colour where he can find it again.
    fn used(&self, ui: &DeskWindow) {
        let desk = ui.global::<Desk>();
        if let Some(c) = self.picked(&desk) {
            self.edit(None, move |s| s.used(c));
        }
    }

    pub fn keep(&self, ui: &DeskWindow) {
        if let Some(c) = self.picked(&ui.global::<Desk>()) {
            self.commit(ui, "saved colour", || self.edit(None, move |s| s.keep(c)));
        }
    }

    pub fn brightness_moved(&self, ui: &DeskWindow, place: f32) {
        let percent = (place * 100.0).round().clamp(0.0, 100.0) as u8;
        let doing = self.doing(&ui.global::<Desk>());
        // One he switched off stays off while another is lit. With all of them off, it switches them on.
        let lit = doing.iter().any(|d| d.on && !self.unseen(d.id));
        let (on, off): (Vec<_>, Vec<_>) = doing.into_iter().filter(|d| d.id.dims(&d.light.effect) && (d.on || !lit))
            .filter(|d| !self.unseen(d.id) || self.settings.borrow().last.ram.is_some()) // nothing to dim: he never picked it a colour here
            .partition(|d| d.on && !self.unseen(d.id)); // one that wasn't seen gets its whole colour again
        for d in on {
            self.live.set_brightness(d.id, percent);
            let view = &mut self.lights.borrow_mut()[slot(d.id)];
            if let Some(Ok(Shown { light: Some(l), .. })) = &mut view.state {
                l.brightness = Some(percent);
                view.pending = true;
                self.settings.borrow_mut().now_showing(d.id, l.clone());
            }
        }
        self.give(ui, &off.into_iter().map(|d| (d.id, Light { brightness: Some(percent), ..d.light })).collect::<Vec<_>>());
        self.show(ui);
    }

    // ---- looks ----

    pub fn use_look(&self, ui: &DeskWindow, name: &str) {
        let Some(look) = self.settings.borrow().looks.get(name).cloned() else { return };
        let gone: Vec<LightId> = self.lights.borrow().iter().filter(|v| v.gone()).map(|v| v.id).collect();
        let wanted = LightId::ALL.into_iter().filter(|id| !gone.contains(id)).filter_map(|id| Some((id, look.get(id)?.clone())));
        let name = name.to_string();
        self.commit(ui, "look", || {
            self.edit(None, move |s| s.look = Some(name.clone()));
            self.give(ui, &wanted.collect::<Vec<_>>());
        });
    }

    fn add_look(&self, ui: &DeskWindow, name: &str, look: Look) {
        let name = self.settings.borrow().looks.free_name(name);
        self.commit(ui, "new look", || {
            self.edit(Some(format!("saved look \"{name}\"")), move |s| s.looks.put(&name, look.clone()));
        });
    }

    /// Save what's on under a name that says what it is, ready to be typed over.
    pub fn save_look(&self, ui: &DeskWindow) {
        let look = self.look_now();
        let lit = |id| look.get(id).filter(|l| l.effect != Effect::Off);
        let Some(light) = LightId::ALL.into_iter().find_map(lit) else { return };
        let name = match &light.effect {
            Effect::Solid(c) => c.label(),
            Effect::Breathing(cs) if !cs.is_empty() => cs[0].label(),
            e => capital(e.name()),
        };
        self.add_look(ui, &name, look);
        ui.global::<Desk>().set_naming(0);
    }

    pub fn rename_look(&self, ui: &DeskWindow, old: &str, new: &str) {
        let desk = ui.global::<Desk>();
        desk.set_naming(-1);
        // Enter renames it, and then the box is left with the old name still in its hand.
        if self.settings.borrow().looks.get(old).is_none() {
            return self.show(ui);
        }
        let (old, new) = (old.to_string(), new.trim().to_string());
        let taken = self.settings.borrow().looks.get(&new).is_some();
        if old != new && !new.is_empty() && !taken {
            return self.commit(ui, "name", || {
                self.edit(Some(format!("renamed look \"{old}\" to \"{new}\"")), move |s| {
                    s.looks.rename(&old, &new);
                    if s.look.as_ref() == Some(&old) {
                        s.look = Some(new.clone());
                    }
                });
            });
        }
        if old != new {
            if taken {
                message(ui, &format!("There's already a look called {new}"), true);
            }
            desk.set_looks(model(Vec::new())); // so the box goes back to the real name
        }
        self.show(ui);
    }

    pub fn copy_look(&self, ui: &DeskWindow, name: &str) {
        let (name, new) = (name.to_string(), self.settings.borrow().looks.free_name(&format!("{name} copy")));
        self.commit(ui, "copy", || self.edit(Some(format!("saved look \"{new}\"")), move |s| s.looks.copy(&name, &new)));
    }

    pub fn forget_look(&self, ui: &DeskWindow, name: &str) {
        let name = name.to_string();
        self.commit(ui, "delete", || {
            self.edit(Some(format!("forgot look \"{name}\"")), move |s| {
                s.looks.remove(&name);
                if s.look.as_ref() == Some(&name) {
                    s.look = None;
                }
            })
        });
    }

    pub fn look_file(&self, name: &str) -> Option<LookFile> {
        let look = self.settings.borrow().looks.get(name)?.clone();
        Some(LookFile { name: name.into(), look })
    }

    pub fn import(&self, ui: &DeskWindow, file: LookFile) {
        let name = file.name.trim();
        self.add_look(ui, if name.is_empty() { "Imported" } else { name }, file.look);
    }

    // ---- setup ----

    /// The light whose colour match is open.
    fn matching(&self, ui: &DeskWindow) -> LightId {
        LightId::ALL[ui.global::<Desk>().get_match_light().clamp(0, 3) as usize]
    }

    /// Only here while he drags. Letting go puts it in the file.
    pub fn tune_moved(&self, ui: &DeskWindow, which: i32, place: f32) {
        let id = self.matching(ui);
        let mut tune = self.settings.borrow().setup(id).tune;
        let percent = (place * 100.0).round();
        match which {
            0 => tune.depth = percent as u8,
            1 => tune.warmth = (percent - 50.0) as i8,
            _ => tune.tint = (percent - 50.0) as i8,
        }
        self.settings.borrow_mut().set_tune(id, tune);
        self.live.set_setup(id, self.settings.borrow().setup(id));
        self.show(ui);
    }

    pub fn tune_reset(&self, ui: &DeskWindow) {
        let id = self.matching(ui);
        self.commit(ui, "colour match", || {
            self.edit(None, move |s| s.set_tune(id, Tune::default()));
            self.live.set_setup(id, self.settings.borrow().setup(id));
        });
    }

    pub fn order_picked(&self, ui: &DeskWindow, header: usize, order: Order) {
        self.commit(ui, "colour order", || {
            self.edit(None, move |s| {
                if s.orders.len() <= header {
                    s.orders.resize(header + 1, Order::default());
                }
                s.orders[header] = order;
            });
            self.live.set_setup(LightId::Board, self.settings.borrow().setup(LightId::Board));
        });
    }

    /// For matching: a plain colour on the light being matched.
    pub fn try_colour(&self, ui: &DeskWindow, hex: &str) {
        if let Ok(c) = Colour::parse(hex) {
            self.commit(ui, "colour", || self.give(ui, &[(self.matching(ui), Light::solid(c))]));
        }
    }

    pub fn flip(&self, ui: &DeskWindow, which: &str) {
        let pick = |which: &str| -> fn(&mut Settings) -> &mut bool {
            match which {
                "sign-in" => |s| &mut s.sign_in,
                "lock-off" => |s| &mut s.lock_off,
                "search" => |s| &mut s.search,
                "space" => |s| &mut s.space_preview,
                "mic" => |s| &mut s.mic,
                "steam-leaves" => |s| &mut s.steam_leaves,
                "red-listening" => |s| &mut s.red_listening,
                _ => |s| &mut s.stay,
            }
        };
        let of = pick(which);
        let on = !*of(&mut self.settings.borrow_mut());
        let note = format!("setting {which}: {}", if on { "on" } else { "off" });
        self.commit(ui, "setting", || self.edit(Some(note), move |s| *of(s) = on));
    }

    // ---- when something can't be used ----

    pub fn held_by_windows(&self, ui: &DeskWindow, lights: Vec<LightId>) {
        *self.held.borrow_mut() = lights;
        self.show(ui);
    }

    pub fn unblock(&self, ui: &DeskWindow) {
        if ui.global::<Desk>().get_blocked_way() == "take" {
            self.held.borrow_mut().clear();
            self.send(Job::WindowsLightingOff);
        } else {
            self.live.look_now();
            if on_tab(ui.global::<Desk>().get_selected()) == Some(LightId::Ram) {
                self.live.lights_page(true);
            }
            self.send(Job::LookAtMouse);
        }
        self.show(ui);
    }

    /// Why what's chosen can't be used, what else there is to say, and what the button does.
    fn blocked(&self, desk: &Desk) -> (String, String, &'static str) {
        let lights = self.lights.borrow();
        let mouse = &self.mouse.borrow().state;
        let mouse_gone = matches!(mouse, Some(Err(Error::NotFound(_))));
        let words = |a: &str, b: &str| (a.to_string(), b.to_string(), "again");
        match desk.get_selected() {
            0 if lights.iter().all(LightView::gone) => words(if mouse_gone { "No supported devices found" } else { "No supported lights found" }, ""),
            0 => words("", ""),
            5 => match &lights[slot(LightId::Ram)].state {
                None => words("Checking memory lights…", ""),
                Some(Err(Error::NotFound(_))) => words("Memory lights unavailable", "Check that memory lights are installed and running."),
                Some(Err(Error::Waiting(why))) => words(&capital(why), "Rocker pauses changes to memory lights while a protected game is open."),
                Some(Err(e)) => words("Memory lights did not answer", &capital(&e.to_string())),
                Some(Ok(_)) => words("", ""),
            },
            n if on_tab(n).is_some() => {
                let v = &lights[slot(on_tab(n).expect("just looked"))];
                let kind = rows::kind(v.id);
                if v.gone() {
                    let settings = self.settings.borrow();
                    let back = settings.last.get(v.id).map(|l| rows::describe(&Light { brightness: None, ..l.clone() }).to_lowercase());
                    let more = back.map_or(String::new(), |b| if b == "off" { "It stays off when it returns.".into() } else { format!("It goes back to {b} when it returns.") });
                    words(&format!("{kind} isn't plugged in"), &more)
                } else if self.held.borrow().contains(&v.id) {
                    (format!("Windows is running the {}'s lights", kind.to_lowercase()), String::new(), "take")
                } else if let Some(Err(Error::Timeout(_))) = &v.state {
                    words(&format!("The {} didn’t respond", kind.to_lowercase()), "")
                } else if let Some(Err(e)) = &v.state {
                    words(&format!("{kind} isn't answering"), &(capital(&e.to_string()) + "."))
                } else {
                    words("", "")
                }
            }
            _ if mouse_gone => words("Mouse isn't plugged in", "Its buttons and DPI are kept in the mouse."),
            _ => match mouse {
                Some(Err(e)) => words("Mouse isn't answering", &(capital(&e.to_string()) + ".")),
                _ => words("", ""),
            },
        }
    }

    // ---- putting it all on screen ----

    pub fn show(&self, ui: &DeskWindow) {
        self.wear_theme();
        self.show_theme(ui);
        let desk = ui.global::<Desk>();
        self.show_devices(&desk);
        let (blocked, more, way) = self.blocked(&desk);
        desk.set_blocked(blocked.into());
        desk.set_blocked_more(more.into());
        desk.set_blocked_way(way.into());
        self.show_controls(&desk);
        self.show_looks(&desk);
        self.show_setup(&desk);
        self.mouse.borrow().show(&desk);
        let undo = self.undo.borrow();
        desk.set_undo_name(undo.next().unwrap_or_default().into());
        desk.set_can_undo(undo.next().is_some());
    }

    /// Windows has gone light or dark, and he has the theme following it.
    fn windows_turned(&self) -> bool {
        let theme = &self.settings.borrow().theme;
        theme.mode == rocker_theme::Mode::Windows && theme.dark() != rocker_theme::now().colours.dark
    }

    /// Windows announced a change or the window is visible again.
    pub fn follow_windows(&self, ui: &DeskWindow) {
        if self.windows_turned() {
            self.show(ui);
        }
    }

    /// Every window in this program, if he's just changed it. The tray hears once it's in the file.
    fn wear_theme(&self) {
        let theme = self.settings.borrow().theme.clone();
        if *self.theme.borrow() != theme || self.windows_turned() {
            rocker_theme::set(&theme);
            rocker_theme::repaint();
            *self.theme.borrow_mut() = theme;
        }
    }

    fn show_devices(&self, desk: &Desk) {
        let (lights, held, mouse) = (self.lights.borrow(), self.held.borrow(), self.mouse.borrow());
        let mut devices: Vec<Device> = lights.iter().map(|v| rows::device(v, held.contains(&v.id))).collect();
        let memory = &lights[slot(LightId::Ram)];
        desk.set_memory_count(if matches!(memory.state, Some(Ok(_))) { 2 } else { 0 });
        devices.insert(3, mouse.device()); // the memory comes after it, in place 4
        let gone = std::array::from_fn(|i| devices[i].gone);
        refresh(&desk.get_devices(), &devices).unwrap_or_else(|| desk.set_devices(model(devices)));
        // Windows' own colours can't be read, so ours aren't drawn while it has a device.
        let showing = Showing { lights: std::array::from_fn(|i| lights[i].light().filter(|_| !held.contains(&lights[i].id)).cloned()), gone };
        let mut picture = self.picture.borrow_mut();
        if picture.showing != showing {
            picture.showing = showing;
            desk.set_picture_version(desk.get_picture_version().wrapping_add(1));
        }
    }

    fn show_controls(&self, desk: &Desk) {
        let choices = self.effects(desk).into_iter().map(|e| Choice { id: e.into(), label: rows::effect_name(e), tip: rows::effect_tip(e) });
        let choices: Vec<_> = choices.collect();
        refresh(&desk.get_effects(), &choices).unwrap_or_else(|| desk.set_effects(model(choices)));

        let mut doing = self.doing(desk);
        if desk.get_selected() == 0 {
            doing.retain(|d| !self.unknown(d.id) && !self.unseen(d.id)); // his next change is for it too, but the controls only show what's known
        }
        let lit = doing.iter().any(|d| d.on);
        let effect = self.effect_shown(desk, &doing);
        let same = |e: &str| doing.iter().filter(|d| d.light.effect.name() == e && !d.id.only_one_colour()).map(|d| &d.light.effect).collect::<Vec<_>>();
        let count = match effect {
            "breathing" | "starlight" if !same(effect).is_empty() => shared(same(effect).into_iter().map(|e| colours(e).len())).map_or(4, |n| n as i32),
            _ => -1,
        };
        if count != 2 {
            desk.set_slot(0);
        }
        let place = desk.get_slot() as usize;
        let own = matches!(effect, "wave" | "wheel" | "spectrum") || count == 0;
        let painting = desk.get_selected() == 1 && effect == "painted" && lit && desk.get_blocked().is_empty();
        desk.set_can_paint(painting);
        // The colour for the next key.
        let brush = painting.then(|| self.dials.borrow()[slot(LightId::Keyboard)].colours[0]);
        // A light with only one colour has no say about the second.
        let at = |i: usize| shared(doing.iter().filter(|d| i == 0 || colours(&d.light.effect).len() > i).map(|d| colours(&d.light.effect).get(i).copied())).flatten();
        let unsure = self.unsure(desk);
        desk.set_memory_unsure(unsure.into());
        desk.set_memory_sending(on_tab(desk.get_selected()) == Some(LightId::Ram) && self.lights.borrow()[slot(LightId::Ram)].pending);
        let (now, other) = if unsure.is_empty() { (brush.or(at(place)), at(1 - place)) } else { (None, None) };
        let spot = |c: Option<Colour>| match (c, self.aim.get()) {
            (None, _) => (0.0, 0.0),
            (Some(c), Some((aimed, hue, sat))) if aimed == c => (hue, sat),
            (Some(c), _) => {
                let hsv = rows::color(c).to_hsva();
                (hsv.hue, hsv.saturation)
            }
        };
        let grey = Color::from_rgb_u8(0xC9, 0xCC, 0xD3);
        let ((hue, sat), (other_hue, other_sat)) = (spot(now), spot(other));
        desk.set_lit(lit);
        desk.set_effect(effect.into());
        desk.set_no_colour(own || !lit);
        desk.set_mixed(now.is_none());
        desk.set_colour_count(count);
        desk.set_hue(hue);
        desk.set_sat(sat);
        desk.set_now(now.map_or(grey, rows::color));
        desk.set_other_hue(other_hue);
        desk.set_other_sat(other_sat);
        desk.set_other(other.map_or(grey, rows::color));
        desk.set_hex(now.map_or(String::new(), |c| format!("#{c}")).into());
        desk.set_colour_name(now.map_or("Mixed".into(), Colour::label).into());

        let settings = self.settings.borrow();
        desk.set_memory_animations(settings.try_effects);
        let picked = now.filter(|_| lit && !own);
        let paints = |cs: &[Colour]| cs.iter().map(|&c| rows::paint(c, picked == Some(c))).collect::<Vec<_>>();
        let (saved, recent) = (paints(&settings.saved), paints(&settings.recent));
        refresh(&desk.get_saved(), &saved).unwrap_or_else(|| desk.set_saved(model(saved)));
        refresh(&desk.get_recent(), &recent).unwrap_or_else(|| desk.set_recent(model(recent)));
        desk.set_can_keep(picked.is_some());
        desk.set_kept(picked.is_some_and(|c| settings.saved.contains(&c)));

        let dims: Vec<_> = doing.iter().filter(|d| d.id.dims(&d.light.effect)).collect();
        desk.set_has_brightness(doing.is_empty() || !dims.is_empty());
        let brightness = shared(dims.iter().map(|d| d.light.brightness.unwrap_or(100)));
        desk.set_brightness(brightness.unwrap_or(70) as f32 / 100.0);
        desk.set_brightness_text(brightness.map_or("Mixed".into(), |b| format!("{b}%")).into());
        // Only the keyboard has these, so they're not on the whole desk's page.
        let keys = doing.first().filter(|d| doing.len() == 1 && d.id == LightId::Keyboard).map(|d| &d.light.effect);
        let speed = match keys {
            Some(Effect::Reactive { time, .. }) => Some(3 - (*time).clamp(1, 3) as i32),
            Some(Effect::Wheel(_, s) | Effect::Starlight(_, s)) => Some(*s as i32),
            // Its other two speeds haven't been seen on the real keyboard yet.
            Some(Effect::Wave(_, s)) if settings.try_effects => Some(*s as i32),
            _ => None,
        };
        let direction = match keys {
            Some(Effect::Wave(d, _) | Effect::Wheel(d, _)) => Some((*d == Direction::Right) as i32),
            _ => None,
        };
        desk.set_has_speed(speed.is_some());
        desk.set_has_direction(direction.is_some());
        speed.into_iter().for_each(|n| desk.set_speed(n));
        direction.into_iter().for_each(|n| desk.set_direction(n));
    }

    fn show_looks(&self, desk: &Desk) {
        let (lights, settings) = (self.lights.borrow(), self.settings.borrow());
        let lit = lights.iter().any(|v| v.light().is_some_and(|l| l.effect != Effect::Off));
        let on = |look: &Look| lights.iter().any(|v| v.light().is_some()) && rows::is_on(look, &lights);
        // The one he picked, if two are the same.
        let picked = settings.look.as_ref().filter(|n| settings.looks.get(n).is_some_and(on));
        let current = picked.or_else(|| settings.looks.iter().find(|(_, l)| on(l)).map(|(n, _)| n));
        let all: Vec<_> = settings.looks.iter().map(|(name, look)| rows::look_row(name, look, current == Some(name))).collect();
        desk.set_can_save(lit && current.is_none());
        // A row's text box keeps what was typed in it, so different names need new rows.
        let old = desk.get_looks();
        let same = old.row_count() == all.len() && old.iter().zip(&all).all(|(a, b)| a.name == b.name);
        same.then(|| refresh(&old, &all)).flatten().unwrap_or_else(|| desk.set_looks(model(all)));
    }

    fn show_setup(&self, desk: &Desk) {
        let settings = self.settings.borrow();
        desk.set_sign_in(settings.sign_in);
        desk.set_lock_off(settings.lock_off);
        desk.set_stay(settings.stay);
        desk.set_search(settings.search);
        desk.set_space(settings.space_preview);
        desk.set_apps_page(settings.show_apps());
        desk.set_mic(settings.mic);
        desk.set_steam_leaves(settings.steam_leaves);
        desk.set_red_listening(settings.red_listening);
        desk.set_output_keys(settings.output_keys.as_deref().unwrap_or_default().into());
        let tune = settings.setup(LightId::ALL[desk.get_match_light().clamp(0, 3) as usize]).tune;
        desk.set_depth(tune.depth as f32);
        desk.set_warmth(tune.warmth as f32);
        desk.set_tint(tune.tint as f32);
        let board = &self.lights.borrow()[slot(LightId::Board)].state;
        let headers = board.as_ref().and_then(|s| s.as_ref().ok()).map_or(0, |s| s.headers);
        let place = |i: u8| {
            let order = settings.orders.get(i as usize).copied().unwrap_or_default();
            Order::ALL.iter().position(|o| *o == order).unwrap_or(0) as i32
        };
        let orders: Vec<i32> = (0..headers).map(place).collect();
        refresh(&desk.get_orders(), &orders).unwrap_or_else(|| desk.set_orders(model(orders)));
    }

    /// In real pixels, `wide` millimetres across.
    pub fn paint(&self, w: usize, h: usize, wide: f32) -> Image {
        self.draw(&DESK, wide, w, h)
    }

    /// The keyboard up close, `wide` millimetres across.
    pub fn paint_close(&self, w: usize, h: usize, wide: f32) -> Image {
        self.draw(&KEYS, wide, w, h)
    }

    /// The wide layout's desk, from above.
    #[cfg(feature = "jobs")]
    pub fn paint_flat(&self, w: usize, h: usize, wide: f32) -> Image {
        self.draw(&crate::scene::FLAT, wide, w, h)
    }

    /// The picture on one of the two screens on it.
    #[cfg(feature = "jobs")]
    pub fn paint_glass(&self, edge: bool, w: usize) -> Image {
        let kept = &mut self.picture.borrow_mut().glass[usize::from(edge)];
        if !kept.as_ref().is_some_and(|(at, _)| *at == w) {
            *kept = Some((w, crate::scene::glass(edge, w)));
        }
        kept.as_ref().expect("just made").1.clone()
    }

    fn draw(&self, view: &'static View, wide: f32, w: usize, h: usize) -> Image {
        let picture = &mut *self.picture.borrow_mut();
        let across = (view.wide / wide * w as f32).round() as usize;
        if !picture.scene.as_ref().is_some_and(|s| s.is(view, across)) {
            picture.scene = None; // let go of the old one first, so there are never two in memory
            picture.scene = Some(Scene::new(view, across));
        }
        picture.scene.as_mut().expect("just made").paint(&picture.showing, w, h)
    }

    pub fn paint_mouse(&self, w: usize) -> Image {
        let kept = &mut self.picture.borrow_mut().mouse;
        if !kept.as_ref().is_some_and(|(at, _)| *at == w) {
            *kept = Some((w, crate::scene::mouse(w)));
        }
        kept.as_ref().expect("just made").1.clone()
    }

    // ---- news from the lights and the file ----

    /// Something a light's own thread has to say.
    pub fn heard(&self, ui: &DeskWindow, event: Event) {
        match event {
            Event::State { id, state } => {
                let mut back = None;
                {
                    let view = &mut self.lights.borrow_mut()[slot(id)];
                    if !view.pending {
                        // Plugged back in, it has forgotten its colour. The memory isn't plugged in: its helper went away and came back,
                        // and a colour that never went out is sent by the tray.
                        if id != LightId::Ram && view.gone() && state.is_ok() {
                            back = self.settings.borrow().last.get(id).cloned();
                        }
                        view.state = Some(state);
                    }
                }
                if let Some(light) = back {
                    self.give(ui, &[(id, light)]);
                }
            }
            Event::Settled { id, light, result } => {
                self.edits.set(self.edits.get() + 1); // the file is about to change to match
                let view = &mut self.lights.borrow_mut()[slot(id)];
                view.pending = false;
                if id == LightId::Ram {
                    *self.filed.borrow_mut() = Some(light.clone());
                }
                match (&result, &mut view.state) {
                    (Ok(_), Some(Ok(shown))) => (shown.light, shown.note) = (Some(light), None),
                    (Ok(_), state) => *state = Some(Ok(Shown { light: Some(light), note: None, headers: 0 })),
                    (Err(e), state) => *state = Some(Err(e.clone())),
                }
                if let Err(e) = result {
                    // The complete reply, including device codes, goes to engine.note in Job::Settled.
                    if matches!(e, Error::Timeout(_) | Error::Windows { .. } | Error::Refused(_) | Error::NotFound(_)) {
                        message(ui, &light_failure(id, &e), true);
                        ui.global::<Desk>().set_light_message(true);
                    } else {
                        message(ui, &capital(&e.to_string()), !matches!(e, Error::Waiting(_)));
                    }
                }
            }
            Event::Unread { .. } => {}
            Event::Skipped { id, why } => message(ui, &format!("{}: {why}", rows::kind(id)), false),
        }
        self.show(ui);
    }

    /// The settings file was read. `edits` is how many of this window's changes are in it.
    pub fn settings_read(&self, ui: &DeskWindow, settings: Result<Settings>, edits: u64) {
        // A question asked about the old settings can't authorize an erase after another window changes them.
        let desk = ui.global::<Desk>();
        desk.set_settings_edition(desk.get_settings_edition().wrapping_add(1));
        match settings {
            // The window is ahead of the file, or he's in the middle of a change.
            Ok(s) if edits < self.edits.get() || self.hold.borrow().is_some() => {
                // Only the tray changes this shortcut. A local edit can defer the rest of
                // the file indefinitely, so accept the tray's change even during a drag.
                desk.set_output_keys(s.output_keys.as_deref().unwrap_or_default().into());
                self.settings.borrow_mut().output_keys = s.output_keys;
            }
            Ok(s) => {
                // After a failure the file still has the colour before it. That isn't news, and it isn't what the sticks show.
                let filed = self.filed.replace(s.last.get(LightId::Ram).cloned());
                let same = filed.as_ref() == s.last.get(LightId::Ram);
                for v in self.lights.borrow().iter().filter(|v| !v.pending && (v.id != LightId::Ram || !same)) {
                    if let Some(light) = s.last.get(v.id).filter(|l| self.settings.borrow().last.get(v.id) != Some(l)) {
                        self.live.told(v.id, light.clone());
                    }
                }
                *self.settings.borrow_mut() = s;
                self.show(ui);
            }
            Err(e) => message(ui, &capital(&e.to_string()), true),
        }
    }
}

#[cfg(all(test, feature = "try", feature = "jobs"))]
mod tests {
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant};

    use super::*;

    const WHILE: Duration = Duration::from_millis(500);

    #[test]
    fn settings_ticks_never_wait_for_a_locked_file_or_a_busy_tray() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::io::Write;
        let home = crate::stand_ins();
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let desk = ui.global::<Desk>();
        let (entered, calls) = channel();
        let (release, wait) = channel();
        let wait = std::sync::Mutex::new(wait);
        crate::connect_shortcuts(&ui, move || {
            entered.send(()).unwrap();
            let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(4));
            Some("Alt+Space")
        });
        let path = home.join("settings.json");
        let mut lock = std::fs::OpenOptions::new().write(true).create_new(true).share_mode(0).open(&path).unwrap();
        lock.write_all(br#"{"output_keys":"Ctrl+F9"}"#).unwrap();
        assert_eq!(std::fs::File::open(&path).unwrap_err().raw_os_error(), Some(32));
        let start = Instant::now();
        desk.invoke_setup_opened();
        calls.recv_timeout(WHILE).unwrap();
        for _ in 0..8 { desk.invoke_setup_opened(); }
        assert!(start.elapsed() < WHILE);
        assert!(calls.try_recv().is_err());
        drop(lock);
        release.send(()).unwrap();
        calls.recv_timeout(WHILE).unwrap();
        release.send(()).unwrap();
        assert!(calls.recv_timeout(Duration::from_millis(50)).is_err());

        let file = desk_control::settings::load(&home).unwrap();
        std::fs::remove_file(path).unwrap();
        let live = Live::start(LightId::ALL.map(|id| (None, file.setup(id))), |_| {});
        let (jobs, _inbox) = crate::changes::channel();
        let editor = Editor::new(ui.as_weak(), live, jobs, Settings::default());
        editor.settings_read(&ui, Ok(file), 0);
        assert_eq!(desk.get_output_keys(), "Ctrl+F9");
        editor.edits.set(1);
        editor.settings_read(&ui, Ok(Settings::default()), 0);
        assert!(desk.get_output_keys().is_empty());
        editor.live.finish();
    }

    /// Whether the memory's own thread was told of this colour as one the tray had given it.
    fn was_told(rx: &Receiver<Event>, light: &Light) -> bool {
        let until = Instant::now() + WHILE;
        while let Ok(event) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            if matches!(&event, Event::State { id: LightId::Ram, state: Ok(s) } if s.light.as_ref() == Some(light)) {
                return true;
            }
        }
        false
    }

    #[test]
    fn dimming_leaves_what_he_switched_off_alone_until_all_of_it_is_off() {
        crate::stand_ins();
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let (red, off) = (Light::solid(Colour(200, 0, 0)), Light { effect: Effect::Off, brightness: None });
        let mut file = Settings::default();
        file.now_showing(LightId::Keyboard, red.clone());
        file.now_showing(LightId::Mousemat, red.clone());
        let (tx, _rx) = channel();
        let live = Live::start(LightId::ALL.map(|id| (None, file.setup(id))), move |e| drop(tx.send(e)));
        let (jobs, _inbox) = crate::changes::channel();
        let editor = Editor::new(ui.as_weak(), live, jobs, file);
        let says = |id, state| editor.heard(&ui, Event::State { id, state });
        let shows = |id: LightId| editor.lights.borrow()[slot(id)].light().cloned();
        // Only the two are there. Nothing goes to the memory, because another test counts what it's sent.
        says(LightId::Board, Err(Error::NotFound("no board".into())));
        says(LightId::Ram, Err(Error::NotFound("no helper".into())));
        says(LightId::Keyboard, Ok(Shown { light: Some(red.clone()), note: None, headers: 0 }));
        says(LightId::Mousemat, Ok(Shown { light: Some(off.clone()), note: None, headers: 0 }));
        editor.brightness_moved(&ui, 0.4);
        assert_eq!(shows(LightId::Keyboard), Some(Light { brightness: Some(40), ..red.clone() }));
        assert_eq!(shows(LightId::Mousemat), Some(off.clone()), "dimming the keyboard switched the mousemat on");

        // Both off: the slider switches both on, as it always has.
        editor.power(&ui);
        assert!([LightId::Keyboard, LightId::Mousemat].into_iter().all(|id| shows(id).is_some_and(|l| l.effect == Effect::Off)));
        editor.brightness_moved(&ui, 0.6);
        for id in [LightId::Keyboard, LightId::Mousemat] {
            assert_eq!(shows(id), Some(Light { brightness: Some(60), ..red.clone() }));
        }
        editor.live.finish();
    }

    #[test]
    fn the_memory_gets_every_colour_he_asks_for_and_nothing_else() {
        let folder = crate::stand_ins();
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let sent = || std::fs::read_to_string(folder.join("sent.log")).unwrap_or_default().matches(" ram ").count();
        let before = sent();
        let ok = |light: &Light| Ok(Shown { light: Some(light.clone()), note: None, headers: 0 });
        let failed = || Error::Refused("the helper lost its reply".into());
        let (mine, next, trays) = (Light::solid(Colour(1, 2, 3)), Light::solid(Colour(4, 5, 6)), Light::solid(Colour(7, 8, 9)));

        let mut file = Settings::default();
        file.now_showing(LightId::Ram, mine.clone());
        let (tx, rx) = channel();
        let live = Live::start(LightId::ALL.map(|id| (None, file.setup(id))), move |e| drop(tx.send(e)));
        let (jobs, _inbox) = crate::changes::channel();
        let editor = Editor::new(ui.as_weak(), live, jobs, file.clone());
        let ram = |state| editor.heard(&ui, Event::State { id: LightId::Ram, state });
        // What a light says counts again once the last change to it has ended. Here nobody tells the window that it has.
        let ended = || editor.lights.borrow_mut().iter_mut().for_each(|v| v.pending = false);

        // Its helper went away and came back.
        ram(Err(Error::NotFound("no helper".into())));
        ram(ok(&mine));
        std::thread::sleep(WHILE);
        assert_eq!(sent(), before, "his last colour was sent again by itself");

        // A colour failed. The file still has the one before it, and that's no news about the sticks.
        editor.heard(&ui, Event::Settled { id: LightId::Ram, light: next, result: Err(failed()) });
        editor.settings_read(&ui, Ok(file.clone()), u64::MAX);
        assert!(!was_told(&rx, &mine), "a colour from before the failure was taken for shown");
        assert!(editor.unknown(LightId::Ram));

        // His next press for the whole desk is for the memory too.
        editor.heard(&ui, Event::State { id: LightId::Keyboard, state: ok(&mine) });
        editor.power(&ui);
        std::thread::sleep(WHILE);
        assert_eq!(sent(), before + 1, "lights off left the memory out");

        // The tray gave it another one. That is news, and it's only noted.
        let engine = desk_control::engine::Engine::new(None);
        engine.set_lights(&Look { ram: Some(trays), ..Look::default() });
        let file = engine.settings().unwrap();
        let trays = file.last.ram.clone().unwrap();
        editor.settings_read(&ui, Ok(file), u64::MAX);
        assert!(was_told(&rx, &trays));
        assert_eq!(sent(), before + 2, "only the tray's own");

        // It answers, and can't say what it shows. Lights off is for it all the same, and only once.
        ended();
        ram(Ok(Shown { light: None, note: None, headers: 0 }));
        editor.heard(&ui, Event::State { id: LightId::Keyboard, state: ok(&mine) });
        std::thread::sleep(WHILE);
        assert_eq!(sent(), before + 2, "not knowing its colour sent it one");
        assert!(editor.unseen(LightId::Ram));
        editor.power(&ui);
        assert!(editor.lights.borrow().iter().all(|v| v.light().is_none_or(|l| l.effect == Effect::Off)));
        std::thread::sleep(WHILE);
        assert_eq!(sent(), before + 3, "lights off left the memory lit, because its colour wasn't known");

        // The slider dims the colour he picked last, and never one of another light. A look he saves and Undo have that colour too.
        ended();
        editor.settings.borrow_mut().last.ram = Some(mine.clone());
        ram(Ok(Shown { light: None, note: Some("the last colour may not have reached the sticks".into()), headers: 0 }));
        assert_eq!(editor.look_now().ram.map(|l| l.effect), Some(mine.effect.clone()));
        editor.brightness_moved(&ui, 0.4);
        assert_eq!(editor.lights.borrow()[slot(LightId::Ram)].light(), Some(&Light { brightness: Some(40), ..mine.clone() }));

        // With every other light off, the button says on, and one press is enough.
        let off = Light { effect: Effect::Off, brightness: None };
        ended();
        editor.heard(&ui, Event::State { id: LightId::Keyboard, state: ok(&off) });
        ram(Ok(Shown { light: None, note: None, headers: 0 }));
        assert!(editor.unseen(LightId::Ram));
        editor.power(&ui);
        assert_eq!(editor.lights.borrow()[slot(LightId::Ram)].light().map(|l| l.effect.clone()), Some(mine.effect.clone()));

        // A refused colour, and then a new look that can't see the sticks. His last pick is the refused one, so the page can't show it as set.
        let desk = ui.global::<Desk>();
        desk.set_selected(5);
        for (note, said) in [(Some("the last colour may not have reached the sticks".to_string()), "may not have reached"), (None, "doesn’t know")] {
            ended();
            ram(Ok(Shown { light: None, note, headers: 0 }));
            assert!(desk.get_memory_unsure().contains(said), "the page doesn't say that it isn't known: {}", desk.get_memory_unsure());
            assert!(desk.get_mixed() && desk.get_hex().is_empty() && !desk.get_can_keep(), "a colour nobody has seen was shown as set");
            // The switch says off, so one press turns them on.
            editor.power(&ui);
            assert_eq!(editor.lights.borrow()[slot(LightId::Ram)].light().map(|l| l.effect.clone()), Some(mine.effect.clone()));
            assert!(desk.get_memory_unsure().is_empty() && !desk.get_mixed());
        }
        desk.set_selected(0);
        editor.live.finish();
    }
}
