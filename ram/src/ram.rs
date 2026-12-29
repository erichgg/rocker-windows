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

/// Decision: nothing here remembers what the sticks show. The helper does (`Job::shown`), and two memories came apart more than
/// once: each time one of them skipped a colour he'd asked for. So every colour goes to the helper, and it knows what can be left out.
pub struct Ram {
    link: Box<dyn Link>,
    asked: Option<Instant>,
    // This is a break in communication, never a guess at the current colour.
    fresh: Cell<bool>,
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
        link.there().then_some(Ram { link, asked: None, fresh: Cell::new(true) })
    }

    /// Show this. Waits up to a fifth of a second when the last colour has only just gone.
    pub fn show(&mut self, show: Show) -> Result<(), Trouble> {
        if let Some(left) = self.asked.and_then(|t| GAP.checked_sub(t.elapsed())) {
            std::thread::sleep(left);
        }
        if self.fresh.get() {
            match self.link.ask(&Ask::Forget)? {
                Answer::Done => {}
                // The installed helper refuses unknown messages without opening the driver.
                Answer::No(why) if why == "that isn't something this can be asked" => {}
                other => return Err(trouble(other)),
            }
        }
        self.invalidate();
        let answer = self.link.ask(&Ask::Show(show));
        self.asked = Some(Instant::now());
        match answer? {
            Answer::Done => {
                self.fresh.set(false);
                Ok(())
            }
            other => Err(trouble(other)),
        }
    }

    /// What the sticks say they're showing, for when he opens the page. It never sets anything, and it fails when they can't be
    /// read without that.
    pub fn look(&self) -> Result<[Seen; 2], Trouble> {
        self.read(Ask::Look)
    }

    /// The same for a helper from before `look`. It gives the sticks their own addresses first when they have none, which is four
    /// writes after the PC was off, and never touches a colour.
    pub fn find(&self) -> Result<[Seen; 2], Trouble> {
        self.read(Ask::Find)
    }

    /// Whether the sticks say they're showing this. Colours can be checked whole, and a moving look by its number.
    /// Only straight after `show`: the first helper sets their addresses for this when they have none, and after a colour they do.
    pub fn is_showing(&self, show: Show) -> Result<bool, Trouble> {
        let same = shows(&self.read(Ask::Find)?, show);
        if !same { self.invalidate(); }
        Ok(same)
    }

    /// The caller itself can fail before it gets as far as the pipe.
    pub fn invalidate(&self) {
        self.fresh.set(true);
    }

    fn read(&self, how: Ask) -> Result<[Seen; 2], Trouble> {
        let fresh = self.fresh.replace(true);
        match self.link.ask(&how)? {
            Answer::Found(seen) => {
                self.fresh.set(fresh);
                Ok(seen)
            }
            other => Err(trouble(other)),
        }
    }
}

fn shows(seen: &[Seen; 2], show: Show) -> bool {
    seen.iter().enumerate().all(|(i, s)| match show {
        Show::Colours(sticks) => s.direct && s.colours == sticks[i],
        Show::Off => s.direct && s.colours == [[0; 3]; LIGHTS],
        Show::Wave { .. } => !s.direct && s.effect == 5,
        Show::Spectrum(_) => !s.direct && s.effect == 4,
    })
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

    /// Colour and read requests, excluding the cache reset that never opens the wires.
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
        if *ask != Ask::Forget { s.asked += 1; }
        if let Some(game) = &s.game {
            return Ok(Answer::Game(game.clone()));
        }
        Ok(match *ask {
            Ask::Forget => Answer::Done,
            Ask::Show(show) => {
                s.showing = Some(show);
                Answer::Done
            }
            Ask::Find | Ask::Look => {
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
    fn a_wrong_readback_requires_forget_before_the_next_show() {
        #[derive(Default, Clone)]
        struct Trace(Made, Arc<Mutex<Vec<Ask>>>);
        impl Link for Trace {
            fn there(&self) -> bool { true }
            fn ask(&self, ask: &Ask) -> Result<Answer, Trouble> {
                self.1.lock().unwrap().push(*ask);
                self.0.ask(ask)
            }
        }
        let link = Trace::default();
        let mut ram = Ram::with(Box::new(link.clone())).unwrap();
        let pick = Show::solid([1, 2, 3]);
        ram.show(pick).unwrap();
        link.0.ask(&Ask::Show(Show::Off)).unwrap();
        assert!(!ram.is_showing(pick).unwrap());
        link.1.lock().unwrap().clear();
        ram.show(pick).unwrap();
        assert_eq!(*link.1.lock().unwrap(), [Ask::Forget, Ask::Show(pick)]);
    }

    #[test]
    fn every_colour_he_asks_for_goes_to_the_helper() {
        let made = Made::default();
        let mut ram = Ram::with(Box::new(made.clone())).unwrap();
        let cyan = Show::solid([0, 0xDC, 0xFF]);
        ram.show(cyan).unwrap();
        ram.show(cyan).unwrap();
        assert_eq!((made.asked(), made.showing()), (2, Some(cyan)), "only the helper knows whether it can be left out");
        assert!(ram.is_showing(cyan).unwrap() && !ram.is_showing(Show::Off).unwrap());
    }

    /// Whatever goes wrong with one question, the next colour still goes to the helper.
    #[test]
    fn nothing_that_goes_wrong_keeps_a_colour_back() {
        #[derive(Clone, Default)]
        struct Breaks(Made, Arc<Mutex<Option<Result<Answer, Trouble>>>>);
        impl Link for Breaks {
            fn there(&self) -> bool { true }
            fn ask(&self, ask: &Ask) -> Result<Answer, Trouble> {
                let normal = self.0.ask(ask);
                self.1.lock().unwrap().take().unwrap_or(normal)
            }
        }
        let cyan = Show::solid([0, 0xDC, 0xFF]);
        let other = Seen { direct: true, effect: 5, colours: [[9; 3]; LIGHTS] };
        let wrong = [
            Err(Trouble::Failed("the reply was lost".into())),
            Err(Trouble::Busy("still starting".into())),
            Ok(Answer::No("the wires failed".into())),
            Ok(Answer::Busy("another tool has them".into())),
            Ok(Answer::Game("FC27.exe".into())),
            Ok(Answer::Found([other; 2])),
            Ok(Answer::Done),
        ];
        for reply in wrong {
            for question in 0..3 {
                let link = Breaks::default();
                let mut ram = Ram::with(Box::new(link.clone())).unwrap();
                ram.show(cyan).unwrap();
                *link.1.lock().unwrap() = Some(reply.clone());
                match question {
                    0 => drop(ram.show(cyan)),
                    1 => drop(ram.look()),
                    _ => drop(ram.is_showing(cyan)),
                }
                let before = link.0.asked();
                ram.show(cyan).unwrap();
                assert_eq!(link.0.asked(), before + 1, "{reply:?} to question {question}");
            }
        }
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
    fn delivery_only_the_old_helpers_exact_refusal_allows_a_show() {
        struct Older(Made, &'static str);
        impl Link for Older {
            fn there(&self) -> bool { true }
            fn ask(&self, ask: &Ask) -> Result<Answer, Trouble> {
                if *ask == Ask::Forget { return Ok(Answer::No(self.1.into())); }
                self.0.ask(ask)
            }
        }
        for (why, allowed) in [("that isn't something this can be asked", true), ("only Desk Control may ask", false)] {
            let made = Made::default();
            let mut ram = Ram::with(Box::new(Older(made.clone(), why))).unwrap();
            assert_eq!(ram.show(Show::Off).is_ok(), allowed);
            assert_eq!(made.asked(), u32::from(allowed));
        }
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
