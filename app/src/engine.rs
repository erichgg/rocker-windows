//! The calls a window or the command line uses. Each one opens what it needs, does its job, and lets
//! go, so nothing keeps running. One device failing never stops the others.

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::error::{Error, Result};
use crate::hid::{self, HidInfo};
use crate::log::Log;
use crate::look::{Effect, Light, LightId, Look};
use crate::memory::{self, Memory, Plan, StoredProfile};
use crate::mouse::{Mode, Mouse};
use crate::onboard::{self, Change, Choices};
use crate::razer::Razer;
use crate::session::{Lock, Parts, Session, is_offered, memory_waits};
use crate::settings::{self, Settings};

/// What a light is doing now.
#[derive(Debug, Clone)]
pub struct LightState {
    pub id: LightId,
    pub firmware: String,
    /// None when it can't be known: the board was never set, or another program set its own effect.
    pub light: Option<Light>,
    pub note: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MouseState {
    pub dpi: u16,
    pub rate: u16,
    pub rates: Vec<u16>,
    /// Lowest, highest, and step.
    pub dpi_range: (u16, u16, u16),
    pub mode: Mode,
}

/// How a write to the mouse's memory ended: where the copy of the old one is, and what it says now.
#[derive(Debug, Clone)]
pub struct Stored {
    pub copy: PathBuf,
    pub dpi: u16,
    pub rate: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Done(String),
    /// The device can't do this, so it was left as it was.
    Skipped(String),
    Failed(String),
}

impl Outcome {
    pub fn text(&self) -> &str {
        match self {
            Outcome::Done(s) | Outcome::Skipped(s) | Outcome::Failed(s) => s,
        }
    }
}

pub struct Engine {
    home: PathBuf,
    log: Log,
}

impl Engine {
    pub fn new(home: Option<PathBuf>) -> Engine {
        let home = home.unwrap_or_else(settings::find_home);
        let log = Log::new(&home);
        // A panic in a program with no console would otherwise leave no trace.
        let panic_log = Log::new(&home);
        let show = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            panic_log.line(&format!("CRASH {info}"));
            show(info);
        }));
        if crate::PRIVATE_BUILD || crate::fake::on() { let _ = settings::pending(&home); }
        Engine { home, log }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn log(&self) -> &Log {
        &self.log
    }

    pub fn note(&self, who: &str, outcome: Outcome) -> Outcome {
        let word = match outcome {
            Outcome::Done(_) => "ok",
            Outcome::Skipped(_) => "skipped",
            Outcome::Failed(_) => "FAILED",
        };
        self.log.line(&format!("{word} {who}: {}", outcome.text()));
        outcome
    }

    // ---- settings ----

    pub fn settings(&self) -> Result<Settings> {
        settings::load(&self.home)
    }

    /// Change the settings file. Nothing is written when nothing changed.
    pub fn edit_settings(&self, edit: impl FnOnce(&mut Settings)) -> Result<()> {
        let _lock = Lock::take("settings")?;
        let before = self.settings()?;
        let mut s = before.clone();
        edit(&mut s);
        if s == before {
            return Ok(());
        }
        settings::save(&self.home, &s).inspect_err(|e| self.log.line(&format!("FAILED settings: {e}")))
    }

    pub fn save_look(&self, name: &str, look: Look) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("a look needs a name".into()));
        }
        self.edit_settings(|s| {
            s.looks.put(name, look);
            s.look = Some(name.to_string());
        })?;
        self.log.line(&format!("ok saved look \"{name}\""));
        Ok(())
    }

    pub fn forget_look(&self, name: &str) -> Result<()> {
        if self.settings()?.looks.get(name).is_none() {
            return Err(Error::Invalid(format!("no look called \"{name}\"")));
        }
        self.edit_settings(|s| {
            s.looks.remove(name);
            if s.look.as_deref() == Some(name) {
                s.look = None;
            }
        })?;
        self.log.line(&format!("ok forgot look \"{name}\""));
        Ok(())
    }

    /// Put a saved look on, and remember it as the one in use.
    pub fn use_look(&self, name: &str) -> Result<Vec<(LightId, Outcome)>> {
        let look = self.settings()?.looks.get(name).cloned();
        let look = look.ok_or_else(|| Error::Invalid(format!("no look called \"{name}\"")))?;
        let done = self.set_lights(&look);
        self.edit_settings(|s| s.look = Some(name.to_string()))?;
        Ok(done)
    }

    // ---- reading ----

    /// All three lights and the mouse, each on its own: a missing one is an error in its own slot.
    pub fn devices(&self) -> (Vec<(LightId, Result<LightState>)>, Result<MouseState>) {
        let hids = hid::enumerate();
        let settings = self.settings().unwrap_or_default();
        let state = |id: LightId| {
            if id == LightId::Ram {
                // What was sent last. Asking the sticks is for when he opens the page.
                return Ok(LightState { id, firmware: "AUDA0-E6K5-0101".into(), light: settings.last.get(id).cloned(), note: None });
            }
            let s = Session::open(id, &hids)?;
            let (light, note) = s.read(settings.last.get(id), &settings.setup(id))?;
            Ok(LightState { id, firmware: s.firmware, light, note })
        };
        (LightId::ALL.into_iter().filter(|&id| is_offered(id)).map(|id| (id, state(id))).collect(), self.mouse())
    }

    pub fn mouse(&self) -> Result<MouseState> {
        let _lock = Lock::take("mouse")?;
        mouse_state(&hid::enumerate())
    }

    /// What the mouse keeps in its own memory, from the profile it's on.
    pub fn mouse_choices(&self) -> Result<Choices> {
        self.with_mouse(|mouse| {
            let memory = mouse.read_memory()?;
            let on = mouse.current_profile().ok();
            let find = |test: &dyn Fn(&StoredProfile) -> bool| memory.profiles.iter().find(|p| test(p));
            let profile = find(&|p| Some(p.sector) == on).or_else(|| find(&|p| p.enabled));
            let profile = profile.ok_or_else(|| Error::Invalid("the mouse has no stored profile".into()))?;
            Ok(Choices::read(&profile.bytes()?))
        })
    }

    /// PERMANENT. Save what he changed, after he pressed the button for it.
    pub fn store_choices(&self, was: &Choices, now: &Choices) -> Result<Stored> {
        let plan = self.with_mouse(|m| memory::plan_choices(m, was, now)).inspect_err(|e| self.log.line(&format!("FAILED mouse store: {e}")))?;
        self.store_memory(&plan)
    }

    // ---- lights ----

    /// Set every light the look names, once, and check it. Lights it doesn't name are left alone.
    /// A window uses `live` instead, which holds the devices open.
    pub fn set_lights(&self, look: &Look) -> Vec<(LightId, Outcome)> {
        let wanted = LightId::ALL.into_iter().filter_map(|id| Some((id, look.get(id)?))).filter(|&(id, _)| {
            is_offered(id) || ((crate::PRIVATE_BUILD || crate::fake::on()) && (self.settings().is_ok_and(|s| s.last.ram.is_some())
                || LightId::ALL.into_iter().all(|i| i == id || look.get(i).is_none())))
        });
        let (hids, mut set) = (hid::enumerate(), Vec::new());
        let done = wanted
            .map(|(id, light)| {
                let outcome = self.set_light(id, light, Parts { effect: true, brightness: light.brightness.is_some() }, &hids, &mut set, false);
                (id, self.note(id.name(), outcome.unwrap_or_else(|e| Outcome::Failed(e.to_string()))))
            })
            .collect();
        self.keep(&set, done)
    }

    /// Save what was set, once every light has it: a save can wait seconds for a busy disk, and no light should wait with it.
    fn keep(&self, set: &[(LightId, Light)], mut done: Vec<(LightId, Outcome)>) -> Vec<(LightId, Outcome)> {
        if let Err(e) = self.edit_settings(|s| set.iter().for_each(|(id, light)| s.now_showing(*id, light.clone()))) {
            for (_, outcome) in done.iter_mut().filter(|(id, _)| set.iter().any(|(i, _)| i == id)) {
                *outcome = Outcome::Failed(e.to_string());
            }
        }
        done
    }

    /// The lights with a cable that are plugged in. The board is always there.
    pub fn lights_here(&self) -> Vec<LightId> {
        let hids = hid::enumerate();
        [LightId::Keyboard, LightId::Mousemat].into_iter().filter(|&id| Razer::is_here(id, &hids)).collect()
    }

    /// At sign-in, after sleep, and when a light is plugged back in: put back what was on. A device can be late, so it keeps trying for as
    /// long as it's told to, or until something newer is wanted. A mouse running from its own memory is left alone, because it already
    /// has what it needs. Returns false when something never came back.
    pub fn put_back(&self, which: &[LightId], patience: Duration, overtaken: &dyn Fn() -> bool) -> bool {
        self.restore(which, patience, overtaken, false)
    }

    pub fn restore(&self, which: &[LightId], patience: Duration, overtaken: &dyn Fn() -> bool, after_unlock: bool) -> bool {
        let ready = !which.contains(&LightId::Ram) || settings::flush(&self.home).is_ok();
        let settings = match self.settings() {
            Ok(s) => s,
            Err(e) => {
                self.log.line(&format!("FAILED putting back: {e}"));
                return false;
            }
        };
        let start = Instant::now();
        let light = |id| settings.showing(id);
        let mut lights: Vec<_> = which.iter().filter(|&&id| is_offered(id) && (id != LightId::Ram || ready && (!after_unlock || settings.ram_waits))).filter_map(|&id| Some((id, light(id)?))).collect();
        let mut mouse = settings.mouse.as_ref().filter(|_| which.len() == LightId::ALL.len());
        let mut ram_failed = false;
        let mut waits = settings.ram_waits;
        let mut expected = settings.last.ram.clone();
        let mut sent = false;
        loop {
            let last_try = start.elapsed() >= patience;
            // Quiet until it works or it's given up, so a slow start doesn't fill the log.
            let settled = |who: &str, result: Result<Outcome>| {
                let outcome = result.unwrap_or_else(|e| Outcome::Failed(e.to_string()));
                let failed = matches!(outcome, Outcome::Failed(_));
                if !failed || last_try {
                    self.note(who, outcome);
                }
                !failed
            };
            let (hids, mut set) = (hid::enumerate(), Vec::new());
            lights.retain(|(id, light)| {
                if *id == LightId::Ram && ram_failed {
                    return false;
                }
                let parts = Parts { effect: true, brightness: light.brightness.is_some() };
                let result = (|| {
                    if *id != LightId::Ram { return self.set_light(*id, light, parts, &hids, &mut set, false); }
                    let _lock = Lock::take("ram-delivery")?;
                    let now = self.settings()?;
                    if now.ram_waits != waits || now.last.ram != expected { return Ok(Outcome::Skipped(light.to_string())); }
                    // An automatic send needs the claim saved, even when the file is held.
                    if waits { settings::memory(&self.home, light, false)?; }
                    let result = self.set_light(*id, light, parts, &hids, &mut set, true);
                    waits = true;
                    expected = self.settings()?.last.ram;
                    result
                })();
                sent |= matches!(result, Ok(Outcome::Done(_)));
                // A slow helper can start later. Once it reports a failure, loses the reply, or
                // reads back a different colour, sending again could repeat a hardware write.
                let result = match result {
                    Err(e) if *id == LightId::Ram && !e.never_went() => Ok(Outcome::Failed(e.to_string())),
                    other => other,
                };
                match (*id, result) {
                    (LightId::Ram, Ok(Outcome::Failed(why))) => {
                        ram_failed = true;
                        self.note(id.name(), Outcome::Failed(why));
                        false
                    }
                    (_, result) => !settled(id.name(), result),
                }
            });
            self.keep(&set, Vec::new());
            if let Some(m) = mouse
                && settled("mouse", Lock::take("mouse").and_then(|_lock| change_mouse(Some(m.dpi), Some(m.rate), false)))
            {
                mouse = None;
            }
            let done = lights.is_empty() && mouse.is_none();
            if done || last_try {
                let took = start.elapsed().as_millis();
                let success = done && !ram_failed;
                let status = if !success { "FAILED" } else if sent || which.len() > 1 { "ok" } else { "skipped" };
                self.log.line(&format!("{status} put back, {took} ms"));
                return success;
            }
            for _ in 0..20 {
                if overtaken() {
                    return false;
                }
                sleep(Duration::from_millis(100));
            }
        }
    }

    fn set_light(&self, id: LightId, light: &Light, parts: Parts, hids: &[HidInfo], set: &mut Vec<(LightId, Light)>, automatic: bool) -> Result<Outcome> {
        let name = light.effect.name();
        if !id.effects().contains(&name) {
            return Ok(Outcome::Skipped(format!("can't do {name} by itself, so it was left as it was")));
        }
        let ram = id == LightId::Ram;
        let (delivery, settings) = if ram {
            let (d, s) = settings::Delivery::start(&self.home, light, automatic)?;
            (Some(d), s)
        } else { (None, self.settings()?) };
        let setup = settings.setup(id);
        let mut light = light.clone();
        if id.start_brightness().is_some() {
            light.brightness = light.brightness.or(settings.last.get(id).and_then(|l| l.brightness)).or(id.start_brightness());
        }
        let result = (|| {
            let mut session = Session::open(id, hids)?;
            session.send(&light, parts, &setup)?;
            session.mismatch(&light, &setup)
        })();
        if let Some(d) = delivery {
            let went = if matches!(result, Ok(Some(_))) { settings::Went::Wrong } else { settings::Went::of(&result) };
            d.finish(&self.home, &light, went)?;
        }
        match result {
            Ok(None) => {}
            Ok(Some(why)) => return Ok(Outcome::Failed(why)),
            Err(Error::Waiting(why) | Error::NotFound(why)) if ram => return Ok(Outcome::Skipped(why)),
            Err(e) => return Err(e),
        }
        let checked = if id == LightId::Board { "sent (the board never confirms)" } else { "read back the same" };
        let done = format!("{light}, {checked}");
        if !ram { set.push((id, light)); }
        Ok(Outcome::Done(done))
    }

    pub fn settled<T>(&self, id: LightId, light: &Light, result: &Result<T>) -> Result<()> {
        if id == LightId::Ram {
            return settings::memory(&self.home, light, result.as_ref().is_err_and(Error::never_went));
        }
        if result.is_ok() { self.remember(id, light)?; }
        Ok(())
    }

    /// The first check avoids waking the helper. The second owns the decision.
    pub fn send_waiting(&self) {
        if settings::flush(&self.home).is_ok() && self.settings().is_ok_and(|s| s.ram_waits) && is_offered(LightId::Ram) && memory_waits().is_none()
            && let Ok(_lock) = Lock::take("ram-delivery") && self.settings().is_ok_and(|s| s.ram_waits && s.last.ram.is_some())
        {
            self.put_back(&[LightId::Ram], Duration::ZERO, &|| false);
        }
    }

    /// Keep the colour he picked, so it can be shown again next time.
    pub fn remember(&self, id: LightId, light: &Light) -> Result<()> {
        self.edit_settings(|s| s.now_showing(id, light.clone()))
    }

    // ---- what the tray menu does ----

    pub fn lights_off(&self) -> Result<Vec<(LightId, Outcome)>> {
        Ok(self.set_lights(&Look::all(Light { effect: Effect::Off, brightness: None })))
    }

    /// Back to what each light was doing before it was switched off.
    pub fn lights_on(&self) -> Result<Vec<(LightId, Outcome)>> {
        Ok(self.set_lights(&self.settings()?.lights_on()))
    }

    /// The PC was locked: lights off if he wants that and they're on.
    pub fn locked(&self) -> Result<()> {
        let settings = self.settings()?;
        if settings.lock_off && !settings.locked && !settings.all_off() {
            self.edit_settings(|s| s.locked = true)?;
            self.lights_off()?;
        }
        Ok(())
    }

    /// It was unlocked, or Windows started again: undo what locking did, if it did anything.
    pub fn unlocked(&self) -> Result<()> {
        if self.settings()?.locked {
            self.lights_on()?;
            self.edit_settings(|s| s.locked = false)?;
        }
        Ok(())
    }

    /// An app hears him through a microphone now, or none does. If he wants it, the keyboard and mousemat are red for that long.
    /// Nothing is saved as a colour he picked, so what they go back to is what they'd have had anyway. One he's switched off, or
    /// whose colour isn't known, stays as it is.
    pub fn listening(&self, heard: bool) -> Result<()> {
        const RED: [LightId; 2] = [LightId::Keyboard, LightId::Mousemat];
        let settings = self.settings()?;
        if heard && settings.red_listening && !settings.locked {
            let lit = |id: &LightId| settings.showing(*id).is_some_and(|l| l.effect != Effect::Off);
            let lights: Vec<_> = RED.into_iter().filter(lit).collect();
            if lights.is_empty() {
                return Ok(());
            }
            // First, so that however this ends, the next start knows there's something to put back.
            self.edit_settings(|s| s.red_now = true)?;
            let hids = hid::enumerate();
            for id in lights {
                let red = Light::solid(crate::look::Colour(255, 0, 0));
                let done = self.set_light(id, &red, Parts { effect: true, brightness: false }, &hids, &mut Vec::new(), false);
                // An unplugged one is no fault, and it's asked again when it's back.
                self.note(&format!("{} while an app is listening", id.name()), done.unwrap_or_else(|e| Outcome::Failed(e.to_string())));
            }
        } else if settings.red_now {
            self.put_back(&RED, Duration::from_secs(4), &|| false);
            self.edit_settings(|s| s.red_now = false)?;
        }
        Ok(())
    }

    /// Change brightness only, keeping each light's effect.
    pub fn set_brightness(&self, ids: &[LightId], brightness: u8) -> Vec<(LightId, Outcome)> {
        let (hids, mut set) = (hid::enumerate(), Vec::new());
        let mut one = |id: LightId| {
            let settings = self.settings()?;
            let now = if id == LightId::Ram {
                settings.last.get(id).cloned()
            } else {
                Session::open(id, &hids)?.read(settings.last.get(id), &settings.setup(id))?.0
            };
            let Some(now) = now else {
                return Ok(Outcome::Skipped("its colour isn't known yet, so there's nothing to dim; set a colour first".into()));
            };
            let light = Light { brightness: Some(brightness), ..now };
            self.set_light(id, &light, Parts { effect: false, brightness: true }, &hids, &mut set, false)
        };
        let done = ids.iter().filter(|&&id| is_offered(id)).map(|&id| (id, one(id).unwrap_or_else(|e: Error| Outcome::Failed(e.to_string()))));
        let done = done.map(|(id, o)| (id, self.note(id.name(), o))).collect();
        self.keep(&set, done)
    }

    // ---- mouse ----

    /// Change only what differs. Lasts until the mouse loses power; its own memory isn't touched.
    /// `take_over` allows switching it from its own memory to software mode, which a change needs.
    pub fn set_mouse(&self, dpi: Option<u16>, rate: Option<u16>, take_over: bool) -> Outcome {
        let result = Lock::take("mouse").and_then(|_lock| change_mouse(dpi, rate, take_over));
        self.note("mouse", result.unwrap_or_else(|e| Outcome::Failed(e.to_string())))
    }

    // ---- the mouse's own memory ----

    fn with_mouse<T>(&self, job: impl FnOnce(&Mouse) -> Result<T>) -> Result<T> {
        let _lock = Lock::take("mouse")?;
        job(&Mouse::open(&hid::enumerate())?)
    }

    pub fn read_memory(&self) -> Result<Memory> {
        self.with_mouse(Mouse::read_memory)
    }

    pub fn plan_one_speed(&self, dpi: u16, rate: u16) -> Result<Plan> {
        self.with_mouse(|m| memory::plan_one_speed(m, dpi, rate))
    }

    pub fn plan_change(&self, change: &Change) -> Result<Plan> {
        self.with_mouse(|m| memory::plan_change(m, |now, limits| onboard::apply(now, change, limits)))
    }

    /// From this copy, or the newest one. Returns which it was.
    pub fn plan_restore(&self, copy: Option<&Path>) -> Result<(PathBuf, Plan)> {
        let (path, saved) = match copy {
            Some(p) => (p.to_path_buf(), memory::read_copy(p)?),
            None => memory::newest_copy(&self.home.join("backup"))?,
        };
        self.with_mouse(|m| memory::plan_restore(m, &saved)).map(|plan| (path, plan))
    }

    /// PERMANENT. Only after he's seen the plan and said yes.
    pub fn store_memory(&self, plan: &Plan) -> Result<Stored> {
        let done = self.with_mouse(|m| {
            let copy = memory::store(m, plan, &self.home.join("backup"), &Log::stamp(), &|text| self.log.line(text))?;
            Ok(Stored { copy, dpi: m.dpi()?, rate: m.rate()? })
        });
        match &done {
            Ok(s) => self.log.line(&format!("ok mouse memory stored, {} DPI, {} Hz", s.dpi, s.rate)),
            Err(e) => self.log.line(&format!("FAILED mouse store: {e}")),
        }
        done
    }

    /// Remember the mouse settings `apply` puts back.
    pub fn remember_mouse(&self, dpi: u16, rate: u16) -> Result<()> {
        self.edit_settings(|s| {
            let software_mode = s.mouse.as_ref().is_some_and(|m| m.software_mode);
            s.mouse = Some(settings::MouseSettings { dpi, rate, software_mode });
        })
    }
}

fn mouse_state(hids: &[HidInfo]) -> Result<MouseState> {
    let m = Mouse::open(hids)?;
    Ok(MouseState { dpi: m.dpi()?, rate: m.rate()?, rates: m.rates()?, dpi_range: m.dpi_range()?, mode: m.mode()? })
}

fn change_mouse(dpi: Option<u16>, rate: Option<u16>, take_over: bool) -> Result<Outcome> {
    let m = Mouse::open(&hid::enumerate())?;
    let (now_dpi, now_rate) = (m.dpi()?, m.rate()?);
    let new_dpi = dpi.filter(|&d| d != now_dpi);
    let new_rate = rate.filter(|&r| r != now_rate);
    if new_dpi.is_none() && new_rate.is_none() {
        return Ok(Outcome::Done(format!("already {now_dpi} DPI, {now_rate} Hz; nothing written")));
    }
    if m.mode()? != Mode::Software {
        if !take_over {
            return Ok(Outcome::Skipped(format!(
                "left at {now_dpi} DPI, because it's running from its own memory. Store the DPI there with \
                 onboard-dpi, or set software_mode to true in settings.json"
            )));
        }
        m.set_mode(Mode::Software)?;
    }
    if let Some(r) = new_rate {
        m.set_rate(r)?;
    }
    if let Some(d) = new_dpi {
        m.set_dpi(d)?;
    }
    let (got_dpi, got_rate) = (m.dpi()?, m.rate()?);
    let good = dpi.is_none_or(|d| d == got_dpi) && rate.is_none_or(|r| r == got_rate);
    let text = format!("reads back {got_dpi} DPI, {got_rate} Hz");
    Ok(if good { Outcome::Done(text) } else { Outcome::Failed(format!("{text}, which isn't what was asked")) })
}
