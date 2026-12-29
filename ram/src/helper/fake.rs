//! Made-up sticks that behave the way the receipt says the real ones do, on a made-up set of wires. Every test uses these.
//! It keeps every message, and it's as slow as the real wires are at 100,000 bits a second.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::guard::{For, Guard, NAME, Place, Result, Transfer, What, Wires};
use crate::job::{OpenError, Pc};

pub struct Chip {
    pub address: u8,
    pub slot: u8,
    pub registers: BTreeMap<u16, u8>,
    point: u16,
    picked: bool,
    pub ready: Option<Instant>,
}

/// What can go wrong with one message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// It never reaches the chip.
    Lost,
    /// The chip does it, but the answer is lost.
    ReplyLost,
    /// Nobody answers.
    Silent,
    /// The byte that comes back is wrong.
    WrongByte,
}

pub struct World {
    pub chips: Vec<Chip>,
    pub controller: u32,
    pub protected: bool,
    pub game: Option<String>,
    /// Something at this address that isn't a light chip.
    pub stranger: Option<u8>,
    pub sent: Vec<(u8, What)>,
    /// The same, as the driver would get them.
    pub raw: Vec<Transfer>,
    pub opened: u32,
    /// Handles on the driver that are open now.
    pub open: u32,
    /// Break the wires after this many messages.
    pub fails_after: Option<usize>,
    /// This goes wrong with this one message, counted from the first one ever (`raw`).
    pub fault: Option<(usize, Fault)>,
    /// The chip moves, but the controller reports a timeout.
    pub lose_move_reply: Option<u8>,
    pub now: Instant,
    pub settle: Duration,
    /// How much longer every wait takes than it was asked to, as Windows' own waits do.
    pub oversleep: Duration,
    pub busy: u32,
    pub slow: bool,
}

#[derive(Clone)]
pub struct Fake(pub Rc<RefCell<World>>);

impl Fake {
    /// Two sticks at these addresses, showing the rainbow they start with.
    pub fn at(addresses: [u8; 2]) -> Fake {
        let chip = |(i, address): (usize, u8)| {
            let mut registers: BTreeMap<u16, u8> = NAME.iter().enumerate().map(|(i, b)| (0x1000 + i as u16, *b)).collect();
            registers.extend([(0x8020, 0), (0x8021, 5)]);
            Chip { address, slot: [1, 3][i], registers, point: 0, picked: false, ready: None }
        };
        let chips = addresses.into_iter().enumerate().map(chip).collect();
        let (controller, protected) = (0x7A23_8086, true);
        Fake(Rc::new(RefCell::new(World {
            chips, controller, protected, game: None, stranger: None, sent: vec![], raw: vec![], opened: 0, open: 0,
            fails_after: None, fault: None, lose_move_reply: None, slow: false, now: Instant::now(), settle: Duration::ZERO, oversleep: Duration::ZERO, busy: 0,
        })))
    }

    pub fn guard(&self) -> Guard<Fake> {
        self.0.borrow_mut().open += 1;
        Guard::new(self.clone(), &[], For::Colour).unwrap()
    }

    pub fn register(&self, stick: usize, register: u16) -> u8 {
        self.0.borrow().chips[stick].registers.get(&register).copied().unwrap_or(0)
    }

    /// Everything that was written since the last time, as address, register, and bytes. Names being asked for are left out.
    pub fn written(&self) -> Vec<(u8, u16, Vec<u8>)> {
        let (mut out, mut point) = (vec![], 0);
        for (at, what) in self.0.borrow_mut().sent.drain(..) {
            match what {
                What::Point(r) => point = r,
                What::Write(b) => out.push((at, point, vec![b])),
                What::WriteThree(b) => out.push((at, point, b.to_vec())),
                What::Listen | What::Read(_) => {}
            }
        }
        out
    }
}

impl Wires for Fake {
    fn now(&self) -> Instant { self.0.borrow().now }
    fn wait(&mut self, time: Duration) {
        let mut w = self.0.borrow_mut();
        let over = w.oversleep;
        w.now += time + over;
    }

    fn controller(&mut self) -> Result<u32> {
        Ok(self.0.borrow().controller)
    }

    fn identity_is_protected(&mut self) -> Result<bool> {
        Ok(self.0.borrow().protected)
    }

    fn transfer(&mut self, t: Transfer) -> Result<Option<u8>> {
        let mut w = self.0.borrow_mut();
        let (at, what) = (t.address(), t.what());
        w.sent.push((at, what));
        w.raw.push(t);
        if w.slow {
            // 9 bits a byte, and a start and a stop: address, command, then what follows.
            let bytes = match what {
                What::Listen => 2,
                What::Read(_) | What::Point(_) => 4,
                What::Write(_) => 3,
                What::WriteThree(_) => 6,
            };
            let until = Instant::now() + Duration::from_micros((bytes * 9 + 2) * 10);
            while Instant::now() < until {
                std::hint::spin_loop();
            }
        }
        if w.fails_after.is_some_and(|n| w.sent.len() > n) {
            return Err("the wires were busy".into());
        }
        let fault = w.fault.filter(|(n, _)| *n + 1 == w.raw.len()).map(|(_, fault)| fault);
        match fault {
            Some(Fault::Lost) => return Err("the message was lost".into()),
            Some(Fault::Silent) => return Ok(None),
            _ => {}
        }
        let stranger = w.stranger == Some(at);
        let mut answer = stranger.then_some(0x55);
        let (now, settle) = (w.now, w.settle);
        for chip in w.chips.iter_mut().filter(|c| c.address == at && c.ready.is_none_or(|t| t <= now)) {
            let byte = match what {
                What::Listen => 0,
                What::Read(0x81) => chip.registers.get(&chip.point).copied().unwrap_or(0),
                What::Read(c) => c.wrapping_sub(0xA0),
                What::Point(r) => {
                    chip.point = r;
                    0
                }
                What::Write(b) => {
                    match chip.point {
                        0x80F8 => chip.picked = b == chip.slot,
                        0x80F9 if chip.picked => {
                            chip.address = b >> 1;
                            chip.ready = Some(now + settle);
                        }
                        r => drop(chip.registers.insert(r, b)),
                    }
                    0
                }
                What::WriteThree(three) => {
                    chip.registers.extend((chip.point..).zip(three));
                    0
                }
            };
            // A low bit wins when two chips answer at the shared address.
            answer = Some(answer.unwrap_or(0xff) & byte);
        }
        if let Some(to) = w.lose_move_reply
            && at == 0x77 && what == What::Write(to << 1)
        {
            w.lose_move_reply = None;
            return Err("lost the reply to the move".into());
        }
        match fault {
            Some(Fault::ReplyLost) => Err("the reply was lost".into()),
            Some(Fault::WrongByte) => Ok(answer.map(|b| b ^ 1)),
            _ => Ok(answer),
        }
    }
}

/// The driver's handle, so a test can see that it's closed again.
pub struct Opened(Fake);

impl Wires for Opened {
    fn now(&self) -> Instant { self.0.now() }
    fn wait(&mut self, time: Duration) { self.0.wait(time); }

    fn controller(&mut self) -> Result<u32> {
        self.0.controller()
    }
    fn identity_is_protected(&mut self) -> Result<bool> {
        self.0.identity_is_protected()
    }
    fn transfer(&mut self, t: Transfer) -> Result<Option<u8>> {
        self.0.transfer(t)
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        self.0.0.borrow_mut().open -= 1;
    }
}

impl Pc for Fake {
    type Wires = Opened;

    fn game(&mut self) -> Option<String> {
        self.0.borrow().game.clone()
    }

    fn open(&mut self) -> std::result::Result<Opened, OpenError> {
        let mut w = self.0.borrow_mut();
        if w.busy > 0 {
            w.busy -= 1;
            return Err(OpenError::Busy("another hardware tool is busy".into()));
        }
        (w.opened, w.open) = (w.opened + 1, w.open + 1);
        Ok(Opened(self.clone()))
    }
}

pub const PLACES: [Place; 3] = [Place::First, Place::Second, Place::Start];
