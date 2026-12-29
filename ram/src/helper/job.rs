//! One command, from start to finish: is a game running, open the driver, prove the chips, do it, and close the driver again.

use std::time::{Duration, Instant};

use crate::guard::{APPLY, COLOURS, DIRECT, DIRECTION, EFFECT, For, Guard, Place, Result, SPEED, Wires};
use crate::wire::{Answer, Ask, LIGHTS, Seen, Show, Speed, Stick};

/// Only opening the controller can ask for a retry. Once open, every failure stops the command.
#[derive(Debug)]
pub enum OpenError {
    Busy(String),
    Failed(String),
}

/// The chip's numbers for its own effects.
const SPECTRUM: u8 = 4;
const WAVE: u8 = 5;

/// This PC, or a made-up one.
pub trait Pc {
    /// The wires, with the shared lock held for as long as they're open.
    type Wires: Wires;
    /// A running game whose anti-cheat may mind the driver being used.
    fn game(&mut self) -> Option<String>;
    fn open(&mut self) -> std::result::Result<Self::Wires, OpenError>;
}

/// After this long another program, or sleep, may have changed the sticks, so they get all of it again.
const STILL_TRUE: Duration = Duration::from_secs(10);

/// What this run of the helper remembers. The helper ends soon after the last command, and this goes with it.
///
/// Decision: `shown` is the one place that knows what the sticks show, for Rocker too. None is "nobody knows", and then a colour
/// he asks for always goes out whole. Every command starts by taking it out, and only one that ends well puts it back, so nothing
/// that goes wrong on the way can leave it standing.
#[derive(Default)]
pub struct Job {
    named: Vec<Place>,
    shown: Option<(Show, Instant)>,
}

impl Job {
    /// The caller never got its answer.
    pub fn forget(&mut self) {
        self.shown = None;
    }

    pub fn run(&mut self, ask: Ask, pc: &mut impl Pc) -> Answer {
        let shown = self.shown.take().filter(|(_, at)| at.elapsed() < STILL_TRUE);
        if ask == Ask::Forget {
            return Answer::Done;
        }
        if let (Ask::Show(new), Some((old, _))) = (ask, shown)
            && new == old
        {
            self.shown = shown;
            return Answer::Done; // the driver isn't even opened
        }
        if let Some(game) = pc.game() {
            return Answer::Game(game);
        }
        let wires = match pc.open() {
            Ok(wires) => wires,
            Err(OpenError::Busy(why)) => return Answer::Busy(why),
            Err(OpenError::Failed(why)) => return Answer::No(why),
        };
        match self.go(ask, shown, wires) {
            Ok(answer) => {
                if let Ask::Show(new) = ask {
                    self.shown = Some((new, Instant::now()));
                }
                answer
            }
            // Halfway through, nobody knows what they show, so nothing is remembered.
            Err(why) => {
                self.named.clear();
                Answer::No(why)
            }
        }
    }

    fn go(&mut self, ask: Ask, mut shown: Option<(Show, Instant)>, wires: impl Wires) -> Result<Answer> {
        let what_for = if let Ask::Show(_) = ask { For::Colour } else { For::Look };
        let mut g = Guard::new(wires, &self.named, what_for)?;
        if g.prove_sticks()? {
            shown = None;
        }
        self.named = g.named().to_vec();
        let Ask::Show(new) = ask else {
            let seen = [see(&mut g, Place::First)?, see(&mut g, Place::Second)?];
            // Something else changed the sticks if they show anything but what's remembered. Then it's forgotten, so asking for the
            // same colour again sends it. Nothing is sent from here.
            self.shown = shown.filter(|(old, _)| seen.iter().enumerate().all(|(i, now)| shows(now, *old, i)));
            return Ok(Answer::Found(seen));
        };
        for (i, at) in Place::STICKS.into_iter().enumerate() {
            match colours(new, i) {
                Some(now) => paint(&mut g, at, &now, shown.and_then(|(s, _)| colours(s, i)))?,
                None => move_by_itself(&mut g, at, new)?,
            }
        }
        Ok(Answer::Done)
    }
}

/// The colours this stick should follow, or None for one of its own effects.
fn colours(show: Show, stick: usize) -> Option<Stick> {
    match show {
        Show::Colours(sticks) => Some(sticks[stick]),
        Show::Off => Some([[0; 3]; LIGHTS]),
        Show::Wave { .. } | Show::Spectrum(_) => None,
    }
}

/// Whether what was read back is what this look should be. A moving look's speed and direction aren't read back.
fn shows(seen: &Seen, show: Show, stick: usize) -> bool {
    match show {
        Show::Colours(_) | Show::Off => seen.direct && Some(seen.colours) == colours(show, stick),
        Show::Wave { .. } => !seen.direct && seen.effect == WAVE,
        Show::Spectrum(_) => !seen.direct && seen.effect == SPECTRUM,
    }
}

/// Only the lights that differ from what this stick is already following.
fn paint<W: Wires>(g: &mut Guard<W>, at: Place, now: &Stick, was: Option<Stick>) -> Result<()> {
    if was.is_none() {
        g.write(at, DIRECT, &[1])?;
        g.write(at, APPLY, &[1])?;
    }
    for (i, &[r, green, b]) in now.iter().enumerate() {
        if was.is_none_or(|w| w[i] != now[i]) {
            g.write(at, COLOURS + 3 * i as u16, &[r, b, green])?;
        }
    }
    Ok(())
}

fn move_by_itself<W: Wires>(g: &mut Guard<W>, at: Place, show: Show) -> Result<()> {
    let (effect, speed, back) = match show {
        Show::Wave { back, speed } => (WAVE, speed, back),
        Show::Spectrum(speed) => (SPECTRUM, speed, false),
        Show::Colours(_) | Show::Off => unreachable!("those are painted"),
    };
    // 0 is the fastest and 4 the slowest.
    let speed = match speed {
        Speed::Slow => 3,
        Speed::Normal => 2,
        Speed::Fast => 1,
    };
    for (register, value) in [(EFFECT, effect), (SPEED, speed), (DIRECTION, back as u8), (APPLY, 1), (DIRECT, 0), (APPLY, 1)] {
        g.write(at, register, &[value])?;
    }
    Ok(())
}

fn see<W: Wires>(g: &mut Guard<W>, at: Place) -> Result<Seen> {
    let mut seen = Seen { direct: g.read(at, DIRECT)? == 1, effect: g.read(at, EFFECT)?, colours: [[0; 3]; LIGHTS] };
    for (i, light) in seen.colours.iter_mut().enumerate() {
        let mut part = |n: u16| g.read(at, COLOURS + 3 * i as u16 + n);
        *light = [part(0)?, part(2)?, part(1)?];
    }
    Ok(seen)
}

/// The first run: it only reads, and changes no light. Ok means it's all as the receipt says. The lines are for the log.
pub fn look(pc: &mut impl Pc, say: &mut dyn FnMut(String)) -> Result<()> {
    if let Some(game) = pc.game() {
        return Err(format!("{game} is running, so the driver wasn't opened. Close it and run this again"));
    }
    let wires = pc.open().map_err(|e| match e { OpenError::Busy(why) | OpenError::Failed(why) => why })?;
    let mut g = Guard::new(wires, &[], For::Look)?;
    say("The memory wires are Intel's 8086:7A23, as expected.".into());
    say("SPD Write Disable is on, so the memory's identity chips are protected.".into());
    let mut good = Vec::new();
    for at in [Place::First, Place::Second, Place::Start] {
        let line = if !g.anyone_at(at)? {
            "nobody answers".into()
        } else {
            let said = g.count(at)?;
            let fine = said.iter().copied().eq(0..16);
            if fine {
                good.push(at);
            }
            format!("something answers, and counts {said:?}: {}", if fine { "a light chip" } else { "NOT a light chip" })
        };
        say(format!("{:#04X}: {line}", at.address()));
    }
    say("Its name wasn't read, because that needs a write to the chip. It's read before the first colour.".into());
    if good.starts_with(&Place::STICKS) {
        say("Both sticks are at their own addresses already.".into());
    } else if good == [Place::Start] {
        say("The sticks are still at the address they share. They get their own before the first colour.".into());
    } else {
        return Err("this isn't what the receipt says to expect, so stop here. No light was changed".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "job_tests.rs"]
mod tests;
