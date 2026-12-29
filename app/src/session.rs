//! One light, kept open. Finding and opening a device takes longer than sending it a colour, so a window
//! holds a session for as long as it's open.

use std::ptr::null;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, ReleaseMutex, SetEvent, WaitForMultipleObjects, WaitForSingleObject};

use crate::aura::Aura;
use crate::error::{Error, Result};
use crate::hid::HidInfo;
use crate::look::{Colour, Effect, Light, LightId};
use crate::razer::Razer;
use crate::settings::Setup;

/// Only the window and the small panel set this up. Each has its own process, and the event lives until that process ends.
static CLOSED: OnceLock<usize> = OnceLock::new();

thread_local! {
    /// This device is only asked what it has, so nothing of his is lost when the window or panel goes before it has answered.
    static ONLY_LOOKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Look at a light or the mouse, and give that up when the window or panel goes. What he picked, and a save to the mouse, is
/// never given up.
///
/// Decision (29 December 2026): only a look gives up. When a colour he had just picked gave up its turn too, the light never got
/// it and it wasn't saved, although the light was only busy for a moment.
///
/// Decision (29 December 2026): it's also given up between two questions to the device, on any make of it. The next window waits
/// for the last one's program to end, and that one read the whole mouse first, over 20 seconds on a full PC.
pub fn only_looking<T>(look: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) { ONLY_LOOKING.set(self.0); }
    }
    let _restore = Restore(ONLY_LOOKING.replace(true));
    look()
}

/// An error once nobody is looking any more. Asked before each question of a look. None of them changes anything on a device, so
/// there's nothing to put back.
pub(crate) fn still_wanted() -> Result<()> {
    if ONLY_LOOKING.get() && closed() { Err(Error::Timeout("the window closed before this was read".into())) } else { Ok(()) }
}

/// The window or panel of this program has closed.
pub(crate) fn closed() -> bool {
    // SAFETY: the event stays valid until this program ends, and this only reads whether it's set.
    CLOSED.get().is_some_and(|&event| event != 0 && unsafe { WaitForSingleObject(event as HANDLE, 0) } == WAIT_OBJECT_0)
}

/// Call the returned function when the window or panel goes, to end every look that's still going on or waiting for its turn.
pub fn closer() -> impl FnOnce() {
    // SAFETY: an unnamed manual-reset event. The handle stays valid for every light thread.
    let event = *CLOSED.get_or_init(|| unsafe { CreateEventW(null(), 1, 0, null()) } as usize);
    move || if event != 0 { unsafe { SetEvent(event as HANDLE) }; }
}

/// One program at a time talks to a device, or to the settings file.
pub struct Lock(HANDLE);

impl Lock {
    pub fn take(what: &str) -> Result<Lock> {
        Self::take_for(what, Self::limit(what))
    }

    /// How long another copy may keep something before this one gives up, in milliseconds.
    fn limit(what: &str) -> u32 {
        match what { "ram" => 3_250, "ram-delivery" => 5_000, _ => 15_000 }
    }

    pub fn take_for(what: &str, timeout_ms: u32) -> Result<Lock> {
        Self::wait(what, timeout_ms, Self::stop())
    }

    fn light(id: LightId) -> Result<Lock> {
        Self::take(id.name())
    }

    /// What ends the wait for a turn early. Nothing does, unless it's only for a look.
    fn stop() -> usize {
        CLOSED.get().copied().filter(|_| ONLY_LOOKING.get()).unwrap_or_default()
    }

    fn wait(what: &str, timeout_ms: u32, stop: usize) -> Result<Lock> {
        // A test with stand-ins mustn't hold up the real program, or another test. Its own programs still share the lock, because
        // they share its folder. The memory lights' tests hold one for 15 seconds, and that kept another test's panel from ending.
        let kind = crate::fake::folder().map(|f| format!("test-{:x}-", of_folder(&f))).unwrap_or_default();
        let name: Vec<u16> = format!("Local\\desk-control-{kind}{what}\0").encode_utf16().collect();
        let h = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        if h.is_null() {
            return Err(Error::Timeout("couldn't make the lock that keeps two copies apart".into()));
        }
        // The mutex comes first, and once a thread has it, nothing interrupts it. A colour to send or check, and the settings,
        // always wait for their turn.
        let handles = [h, stop as HANDLE];
        // SAFETY: both handles stay open throughout the wait. A missing event leaves just the mutex.
        match unsafe { WaitForMultipleObjects(if stop == 0 { 1 } else { 2 }, handles.as_ptr(), 0, timeout_ms) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Lock(h)),
            _ => {
                unsafe { CloseHandle(h) };
                Err(Error::Timeout(format!("another copy of Rocker is still busy with the {what}")))
            }
        }
    }
}

/// A number for a test's folder. A lock's name can't have a backslash in it.
pub(crate) fn of_folder(folder: &std::path::Path) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    folder.to_string_lossy().to_lowercase().replace('/', "\\").hash(&mut h);
    h.finish()
}

impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

pub fn percent(byte: u8) -> u8 {
    ((byte as u16 * 100 + 127) / 255) as u8
}

pub fn byte(percent: u8) -> u8 {
    ((percent.min(100) as u16 * 255 + 50) / 100) as u8
}

fn dimmed(c: Colour, percent: u8) -> Colour {
    let f = |v: u8| ((v as u16 * percent.min(100) as u16 + 50) / 100) as u8;
    Colour(f(c.0), f(c.1), f(c.2))
}

/// The memory lights, once their helper is installed.
fn ram() -> Option<desk_ram::Ram> {
    if crate::fake::on() {
        desk_ram::Ram::with(Box::new(crate::fake::Sticks))
    } else if crate::PRIVATE_BUILD {
        desk_ram::Ram::new()
    } else {
        None
    }
}

/// Without the helper there's no such light, so nothing is sent to it and nothing fails.
pub fn is_offered(id: LightId) -> bool {
    id != LightId::Ram || ram().is_some()
}

pub(crate) fn no_helper() -> Error {
    Error::NotFound("the memory lights' helper isn't installed".into())
}

/// Why the memory lights are left alone just now, if a game is running. It asks Windows, and not the helper or the sticks.
pub(crate) fn memory_waits() -> Option<String> {
    let game = if crate::fake::on() { crate::fake::game() } else { desk_ram::games::running() };
    game.map(|name| desk_ram::Trouble::Game(name).to_string())
}

fn waiting(t: desk_ram::Trouble) -> Error {
    match t {
        desk_ram::Trouble::Game(_) => Error::Waiting(t.to_string()),
        desk_ram::Trouble::Busy(why) => Error::RamBusy(why),
        desk_ram::Trouble::Failed(why) => Error::Refused(why),
    }
}

/// What the sticks are told for this light: the colour corrected and dimmed here, because they can't do either.
fn for_ram(light: &Light, setup: &Setup) -> desk_ram::Show {
    use desk_ram::{Show, Speed};
    match light.effect {
        Effect::Solid(c) => {
            let c = dimmed(setup.tune.colour(c), light.brightness.unwrap_or(100));
            Show::solid([c.0, c.1, c.2])
        }
        Effect::Wave(d, s) => Show::Wave {
            back: d == crate::look::Direction::Left,
            speed: match s {
                crate::look::Speed::Slow => Speed::Slow,
                crate::look::Speed::Normal => Speed::Normal,
                crate::look::Speed::Fast => Speed::Fast,
            },
        },
        Effect::Spectrum => Show::Spectrum(Speed::Normal),
        _ => Show::Off,
    }
}

fn read_ram(sticks: [desk_ram::Seen; 2], last: Option<&Light>, setup: &Setup) -> (Option<Light>, Option<String>) {
    use desk_ram::Show;
    if let Some(light) = last {
        let showing = match for_ram(light, setup) {
            Show::Colours(want) => sticks.iter().zip(want).all(|(s, c)| s.direct && s.colours == c),
            Show::Off => sticks.iter().all(|s| s.direct && s.colours == [[0; 3]; desk_ram::wire::LIGHTS]),
            Show::Wave { .. } => sticks.iter().all(|s| !s.direct && s.effect == 5),
            Show::Spectrum(_) => sticks.iter().all(|s| !s.direct && s.effect == 4),
        };
        if showing { return (Some(light.clone()), None); }
    }
    let [r, g, b] = sticks[0].colours[0];
    let effect = if sticks.iter().all(|s| s.direct && s.colours.iter().all(|c| *c == [r, g, b])) {
        if [r, g, b] == [0; 3] { Effect::Off } else { Effect::Solid(Colour(r, g, b)) }
    } else if sticks.iter().all(|s| !s.direct && s.effect == 5) {
        Effect::Wave(crate::look::Direction::Right, crate::look::Speed::Normal)
    } else if sticks.iter().all(|s| !s.direct && s.effect == 4) {
        Effect::Spectrum
    } else {
        return (None, Some("The sticks are using different or unrecognised lighting".into()));
    };
    (Some(Light { effect, brightness: None }), None)
}

enum Kind {
    Razer(Razer),
    /// Whether it's been put in direct mode yet.
    Board(Aura, bool),
    Ram(desk_ram::Ram),
}

pub struct Session {
    pub id: LightId,
    pub firmware: String,
    kind: Kind,
}

impl Session {
    pub fn open(id: LightId, hids: &[HidInfo]) -> Result<Session> {
        if id == LightId::Ram && crate::fake::folder().is_some_and(|p| p.join("ram-open-timeout").exists()) {
            return Err(Error::Timeout("stand-in session timed out".into()));
        }
        let _lock = Lock::light(id).map_err(|e| if id == LightId::Ram { Error::RamBusy(e.to_string()) } else { e })?;
        let (firmware, kind) = if id == LightId::Board {
            let a = Aura::open(hids)?;
            (a.firmware.clone(), Kind::Board(a, false))
        } else if id == LightId::Ram {
            let r = ram().ok_or_else(no_helper)?;
            ("AUDA0-E6K5-0101".into(), Kind::Ram(r)) // the only chip the helper goes on for
        } else {
            let r = Razer::open(id, hids)?;
            (r.firmware()?, Kind::Razer(r))
        };
        Ok(Session { id, firmware, kind })
    }

    pub fn headers(&self) -> u8 {
        if let Kind::Board(a, _) = &self.kind { a.argb_headers } else { 0 }
    }

    /// Put the board back in direct mode with the next colour, in case it restarted since.
    pub fn arm_again(&mut self) {
        if let Kind::Board(_, armed) = &mut self.kind {
            *armed = false;
        }
    }

    /// Send a colour or effect, brightness, or both, with no check afterwards. `light` is everything the
    /// light should be showing; `parts` says which half changed.
    pub fn send(&mut self, light: &Light, parts: Parts, setup: &Setup) -> Result<()> {
        // Another copy held the sticks all this time, so nothing went to them.
        let _lock = Lock::light(self.id).map_err(|e| match &self.kind {
            Kind::Ram(r) => {
                r.invalidate();
                Error::RamBusy(e.to_string())
            }
            _ => e,
        })?;
        match &mut self.kind {
            Kind::Ram(r) => r.show(for_ram(light, setup)).map_err(waiting),
            Kind::Razer(r) => {
                if let Some(b) = light.brightness.filter(|_| parts.brightness) {
                    r.set_brightness(byte(b))?;
                }
                if parts.effect {
                    r.set_effect(&setup.tune.effect(&light.effect))?;
                }
                Ok(())
            }
            // The board has no brightness of its own in direct mode, so the colour is dimmed instead.
            Kind::Board(a, armed) => {
                let full = light.brightness.unwrap_or(100);
                if let Effect::Breathing(_) | Effect::Spectrum | Effect::Wave(..) = light.effect {
                    let effect = match setup.tune.effect(&light.effect) {
                        Effect::Breathing(cs) => Effect::Breathing(cs.into_iter().map(|c| dimmed(c, full)).collect()),
                        other => other, // it has no way to dim these
                    };
                    *armed = false;
                    return a.set_effect(&effect, &setup.orders);
                }
                let colour = match light.effect {
                    Effect::Solid(c) => dimmed(setup.tune.colour(c), full),
                    _ => Colour(0, 0, 0),
                };
                a.set_colour(colour, &setup.orders, !*armed)?;
                *armed = true;
                Ok(())
            }
        }
    }

    /// None when the device says it's showing this light. The board can't say, so it always passes.
    pub fn mismatch(&self, light: &Light, setup: &Setup) -> Result<Option<String>> {
        if let Kind::Ram(r) = &self.kind {
            // The colour has gone out by now. So whatever stops this is a failure, and never "try again later", which would send
            // it once more.
            let _lock = Lock::light(self.id).inspect_err(|_| r.invalidate()).map_err(|e| Error::Refused(e.to_string()))?;
            let show = for_ram(light, setup);
            let mut same = r.is_showing(show);
            if matches!(same, Err(desk_ram::Trouble::Busy(_))) {
                same = r.is_showing(show);
            }
            let same = same.map_err(|t| Error::Refused(t.to_string()))?;
            return Ok((!same).then(|| format!("asked for {light}, but the sticks say something else")));
        }
        let _lock = Lock::light(self.id)?;
        let Kind::Razer(r) = &self.kind else { return Ok(None) };
        // It says that its keys are painted, but not how.
        if let Effect::Painted(_) = light.effect {
            let bright = light.brightness.is_none_or(|b| r.brightness().is_ok_and(|now| percent(now) == b));
            return Ok((!r.is_painted()? || !bright).then(|| format!("asked for {light}, but it's showing something else")));
        }
        let effect = match r.effect() {
            Err(Error::Invalid(why)) => return Ok(Some(why)), // another program's effect
            other => other?,
        };
        let got = Light { effect, brightness: Some(percent(r.brightness()?)) };
        let want = Light { effect: setup.tune.effect(&light.effect), brightness: light.brightness };
        if got.effect == want.effect && want.brightness.is_none_or(|b| Some(b) == got.brightness) {
            return Ok(None);
        }
        Ok(Some(format!("asked for {want}, but it says {got}")))
    }

    /// The memory sticks asked in the way the helper from before `look` can answer. `picked` are the colours it could be, newest
    /// first: what the sticks hold is that colour corrected for them, and the page shows the one he picked.
    pub fn find(&self, picked: &[Light], setup: &Setup) -> Result<(Option<Light>, Option<String>)> {
        let Kind::Ram(r) = &self.kind else { return Err(Error::Refused("only the memory is asked like this".into())) };
        let _lock = Lock::light(self.id).inspect_err(|_| r.invalidate())?;
        still_wanted()?;
        let sticks = r.find().map_err(waiting)?;
        let his = picked.iter().map(|l| read_ram(sticks, Some(l), setup)).zip(picked).find(|(read, l)| read.0.as_ref() == Some(l));
        Ok(his.map_or_else(|| read_ram(sticks, None, setup), |(read, _)| read))
    }

    /// What it's showing, as the colour he picked. None with a reason when that can't be known. The memory sticks are only read
    /// while his page is open, and not often.
    pub fn read(&self, last: Option<&Light>, setup: &Setup) -> Result<(Option<Light>, Option<String>)> {
        if let Kind::Ram(r) = &self.kind {
            let _lock = Lock::light(self.id).inspect_err(|_| r.invalidate())?;
            still_wanted()?;
            return Ok(read_ram(r.look().map_err(waiting)?, last, setup));
        }
        let _lock = Lock::light(self.id)?;
        let Kind::Razer(r) = &self.kind else { return Ok((last.cloned(), None)) };
        let brightness = Some(percent(r.brightness()?));
        match r.effect() {
            Ok(shown) => {
                let picked = last.map(|l| &l.effect).filter(|e| setup.tune.effect(e) == shown);
                Ok((Some(Light { effect: picked.cloned().unwrap_or(shown), brightness }), None))
            }
            // Painted from here, as far as anyone can tell.
            Err(Error::Invalid(_)) if last.is_some_and(|l| matches!(l.effect, Effect::Painted(_))) && r.is_painted()? => {
                Ok((last.map(|l| Light { effect: l.effect.clone(), brightness }), None))
            }
            Err(Error::Invalid(why)) => Ok((None, Some(why))),
            Err(e) => Err(e),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Parts {
    pub effect: bool,
    pub brightness: bool,
}

impl Parts {
    pub const BOTH: Parts = Parts { effect: true, brightness: true };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panicking_read_restores_the_previous_light_lock_mode() {
        assert!(!ONLY_LOOKING.get());
        let result = std::panic::catch_unwind(|| only_looking(|| panic!("stand-in read failed")));
        assert!(result.is_err());
        assert!(!ONLY_LOOKING.get(), "a later write must still wait for its turn");

        only_looking(|| {
            assert!(ONLY_LOOKING.get());
            only_looking(|| assert!(ONLY_LOOKING.get()));
            assert!(ONLY_LOOKING.get(), "the outer read is still in progress");
        });
        assert!(!ONLY_LOOKING.get());
    }

    #[test]
    fn the_memory_tune_is_applied_once_before_sending_and_on_readback() {
        let mut settings = crate::settings::Settings::default();
        settings.set_tune(LightId::Ram, crate::tune::Tune { depth: 67, warmth: 0, tint: 40 });
        let setup = settings.setup(LightId::Ram);
        let picked = Light::solid(Colour(0, 0xDC, 0xFF));
        let expected = [0, 0x83, 0xFF];
        assert_eq!(for_ram(&picked, &setup), desk_ram::Show::solid(expected));
        let seen = [desk_ram::Seen { direct: true, effect: 0, colours: [expected; desk_ram::wire::LIGHTS] }; 2];
        assert_eq!(read_ram(seen, Some(&picked), &setup).0, Some(picked));
        assert!(settings.setup(LightId::Keyboard).tune.is_neutral());
    }

    #[test]
    fn memory_keeps_the_picker_colour_only_when_the_readback_agrees() {
        use desk_ram::{Seen, wire::LIGHTS};
        let setup = Setup::default();
        let picked = Light { effect: Effect::Solid(Colour(240, 0, 0)), brightness: Some(50) };
        let desk_ram::Show::Colours(sticks) = for_ram(&picked, &setup) else { unreachable!() };
        let seen = sticks.map(|colours| Seen { direct: true, effect: 0, colours });
        assert_eq!(read_ram(seen, Some(&picked), &setup), (Some(picked.clone()), None));
        let other = Seen { colours: [[0, 0, 127]; LIGHTS], ..seen[0] };
        assert!(read_ram([seen[0], other], Some(&picked), &setup).0.is_none());
        let actual = read_ram([other; 2], Some(&picked), &setup).0.unwrap();
        assert_eq!(actual, Light { effect: Effect::Solid(Colour(0, 0, 127)), brightness: None });
    }

    #[test]
    fn every_percent_survives_the_trip_to_a_byte_and_back() {
        assert!((0..=100).all(|p| percent(byte(p)) == p));
        assert_eq!((byte(0), byte(100)), (0, 255));
    }

    #[test]
    fn full_brightness_leaves_a_colour_alone() {
        let c = Colour(0, 0xDC, 0xFF);
        assert_eq!(dimmed(c, 100), c);
        assert_eq!(dimmed(c, 0), Colour(0, 0, 0));
    }

    #[test]
    fn a_folder_has_one_number_however_its_written_and_another_has_its_own() {
        let number = |f: &str| of_folder(std::path::Path::new(f));
        assert_eq!(number(r"C:\Tests\one"), number("c:/tests/one"));
        assert_ne!(number(r"C:\Tests\one"), number(r"C:\Tests\two"));
    }
}
