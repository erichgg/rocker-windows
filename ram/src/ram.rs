//! The memory lights as Desk Control uses them.

use std::cell::Cell;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::link::{Link, Service};
use crate::wire::{Answer, Ask, LIGHTS, Rgb, Seen, Show};

/// Why a light wasn't set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// This game is running, so the lights were left alone. Try again when it's closed.
    Game(String),
    /// The service or controller is still starting. No transfer was attempted.
    Busy(String),
    Failed(String),
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Trouble::Game(name) => write!(f, "the memory lights wait until {name} is closed"),
            Trouble::Busy(why) | Trouble::Failed(why) => f.write_str(why),
        }
    }
}

/// The least time between two colours. The wires also carry the memory's own details, so a drag mustn't fill them: whoever
/// drags keeps only the newest colour while this waits, and the last one always goes.
const GAP: Duration = Duration::from_millis(200);

pub struct Ram {
    link: Box<dyn Link>,
    sent: Cell<Option<Show>>,
    asked: Option<Instant>,
}

impl Show {
    pub fn solid(colour: Rgb) -> Show {
        Show::Colours([[colour; LIGHTS]; 2])
    }
}

impl Ram {
    /// None when the helper isn't installed, and then there's no memory light to show. It starts nothing.
    pub fn new() -> Option<Ram> {
        Ram::with(Box::new(Service))
    }

    pub fn with(link: Box<dyn Link>) -> Option<Ram> {
        link.there().then_some(Ram { link, sent: Cell::new(None), asked: None })
    }

    /// Show this. What was sent last isn't sent again. Waits up to a fifth of a second when the last colour has only just gone.
    pub fn show(&mut self, show: Show) -> Result<(), Trouble> {
        if self.sent.get() == Some(show) {
            return Ok(());
        }
        self.sent.set(None);
        if let Some(left) = self.asked.and_then(|t| GAP.checked_sub(t.elapsed())) {
            std::thread::sleep(left);
        }
        let answer = self.link.ask(&Ask::Show(show));
        self.asked = Some(Instant::now());
        match answer? {
            Answer::Done => {
                self.sent.set(Some(show));
                Ok(())
            }
            other => Err(trouble(other)),
        }
    }

    /// After sleep, or when something else may have changed the sticks: send the next one, whatever was sent last.
    pub fn forget(&self) {
        self.sent.set(None);
    }

    /// What the sticks say they're showing.
    pub fn look(&self) -> Result<[Seen; 2], Trouble> {
        match self.link.ask(&Ask::Find)? {
            Answer::Found(seen) => Ok(seen),
            other => Err(trouble(other)),
        }
    }

    /// Whether the sticks say they're showing this. Colours can be checked whole, and a moving look by its number.
    /// When they aren't, the next one is sent whatever was sent last.
    pub fn is_showing(&self, show: Show) -> Result<bool, Trouble> {
        let same = self.look()?.iter().enumerate().all(|(i, s)| match show {
            Show::Colours(sticks) => s.direct && s.colours == sticks[i],
            Show::Off => s.direct && s.colours == [[0; 3]; LIGHTS],
            Show::Wave { .. } => !s.direct && s.effect == 5,
            Show::Spectrum(_) => !s.direct && s.effect == 4,
        });
        if !same {
            self.forget();
        }
        Ok(same)
    }
}

fn trouble(answer: Answer) -> Trouble {
    match answer {
        Answer::Game(name) => Trouble::Game(name),
        Answer::Busy(why) => Trouble::Busy(why),
        Answer::No(why) => Trouble::Failed(why),
        other => Trouble::Failed(format!("the helper answered something else: {other:?}")),
    }
}

/// Made-up sticks, for Desk Control's own tests. Copies share the same sticks.
#[derive(Clone, Default)]
pub struct Made(Arc<Mutex<MadeState>>);

#[derive(Default)]
struct MadeState {
    showing: Option<Show>,
    asked: u32,
    game: Option<String>,
}

impl Made {
    pub fn showing(&self) -> Option<Show> {
        self.0.lock().unwrap().showing
    }

    /// How often the helper would have been asked.
    pub fn asked(&self) -> u32 {
        self.0.lock().unwrap().asked
    }

    pub fn game(&self, name: Option<&str>) {
        self.0.lock().unwrap().game = name.map(Into::into);
    }
}

impl Link for Made {
    fn ask(&self, ask: &Ask) -> Result<Answer, Trouble> {
        let mut s = self.0.lock().unwrap();
        s.asked += 1;
        if let Some(game) = &s.game {
            return Ok(Answer::Game(game.clone()));
        }
        Ok(match *ask {
            Ask::Show(show) => {
                s.showing = Some(show);
                Answer::Done
            }
            Ask::Find => {
                // They start with their own rainbow.
                let show = s.showing.unwrap_or(Show::Wave { back: false, speed: crate::wire::Speed::Normal });
                let one = |i: usize| match show {
                    Show::Colours(sticks) => Seen { direct: true, effect: 5, colours: sticks[i] },
                    Show::Off => Seen { direct: true, effect: 5, colours: [[0; 3]; LIGHTS] },
                    Show::Wave { .. } => Seen { direct: false, effect: 5, colours: [[0; 3]; LIGHTS] },
                    Show::Spectrum(_) => Seen { direct: false, effect: 4, colours: [[0; 3]; LIGHTS] },
                };
                Answer::Found([one(0), one(1)])
            }
        })
    }

    fn there(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_only_when_something_changed() {
        let made = Made::default();
        let mut ram = Ram::with(Box::new(made.clone())).unwrap();
        let cyan = Show::solid([0, 0xDC, 0xFF]);
        ram.show(cyan).unwrap();
        ram.show(cyan).unwrap();
        assert_eq!((made.asked(), made.showing()), (1, Some(cyan)));
        ram.forget();
        ram.show(cyan).unwrap();
        assert_eq!(made.asked(), 2);
        assert!(ram.is_showing(cyan).unwrap() && !ram.is_showing(Show::Off).unwrap());
    }

    #[test]
    fn a_light_that_was_changed_by_something_else_can_be_sent_again() {
        let made = Made::default();
        let (mut ours, mut other) = (Ram::with(Box::new(made.clone())).unwrap(), Ram::with(Box::new(made.clone())).unwrap());
        let cyan = Show::solid([0, 0xDC, 0xFF]);
        ours.show(cyan).unwrap();
        other.show(Show::Off).unwrap();
        assert!(!ours.is_showing(cyan).unwrap());
        ours.show(cyan).unwrap();
        assert_eq!(made.showing(), Some(cyan));
    }

    #[test]
    fn a_drag_cannot_fill_the_wires() {
        let made = Made::default();
        let mut ram = Ram::with(Box::new(made.clone())).unwrap();
        let start = Instant::now();
        for n in 0..4 {
            ram.show(Show::solid([n, 0, 0])).unwrap();
        }
        assert!(start.elapsed() >= GAP * 3, "four colours took {:?}", start.elapsed());
        assert_eq!((made.asked(), made.showing()), (4, Some(Show::solid([3, 0, 0]))));
    }

    #[test]
    fn a_game_makes_it_wait_and_the_colour_goes_out_after() {
        let made = Made::default();
        let mut ram = Ram::with(Box::new(made.clone())).unwrap();
        made.game(Some("FC27.exe"));
        assert_eq!(ram.show(Show::Off), Err(Trouble::Game("FC27.exe".into())));
        made.game(None);
        ram.show(Show::Off).unwrap();
        assert_eq!(made.showing(), Some(Show::Off));
    }

    #[test]
    fn without_the_helper_there_is_no_light() {
        struct Absent;
        impl Link for Absent {
            fn there(&self) -> bool { false }
            fn ask(&self, _: &Ask) -> Result<Answer, Trouble> { panic!("no helper to ask") }
        }
        assert!(Ram::with(Box::new(Absent)).is_none());
    }
}
