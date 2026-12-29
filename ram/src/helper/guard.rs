//! The guard. PawnIO's module will write to any address on the wires, and the memory's identity and power chips are on the
//! same ones, so this file alone decides what goes out. Nothing else in the program can make a `Transfer`.
//!
//! Decision: Keep the address and register allowlist fixed. Require a reviewed hardware receipt for additions, and never
//! accept an address or register from outside this program.

use std::time::{Duration, Instant};

pub type Result<T> = std::result::Result<T, String>;

/// Where a light chip may be. There's no other address in this program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    First,
    Second,
    /// Where both sticks start after the power's been off.
    Start,
}

impl Place {
    pub const STICKS: [Place; 2] = [Place::First, Place::Second];

    pub fn address(self) -> u8 {
        match self {
            Place::First => 0x71,
            Place::Second => 0x73,
            Place::Start => 0x77,
        }
    }

    /// The two populated sockets on this board. An assigned address doesn't determine the slot.
    fn slot(self) -> Option<u8> {
        match self {
            Place::First => Some(1),
            Place::Second => Some(3),
            Place::Start => None,
        }
    }
}

/// The one chip this was written for.
pub const NAME: &[u8; 15] = b"AUDA0-E6K5-0101";
/// Intel's SMBus controller on this board.
const CONTROLLER: u32 = 0x7A23_8086;

pub const DIRECT: u16 = 0x8020;
pub const EFFECT: u16 = 0x8021;
pub const SPEED: u16 = 0x8022;
pub const DIRECTION: u16 = 0x8023;
pub const APPLY: u16 = 0x80A0;
pub const COLOURS: u16 = 0x8100;
const SLOT: u16 = 0x80F8;
const MOVE_TO: u16 = 0x80F9;
const NAME_AT: u16 = 0x1000;

/// One message on the wires. Only this file can make one, because `at` and `what` can't be set outside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transfer {
    at: Place,
    what: What,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// Is anyone there?
    Listen,
    /// Read one byte, at 0xA0 to 0xAF or 0x81.
    Read(u8),
    /// Say which register comes next.
    Point(u16),
    Write(u8),
    /// One light's three bytes.
    WriteThree([u8; 3]),
}

impl Transfer {
    pub fn address(&self) -> u8 {
        self.at.address()
    }

    pub fn what(&self) -> What {
        self.what
    }
}

/// The wires themselves: PawnIO, or the made-up chip in the tests.
pub trait Wires {
    /// The controller's number, as PCI gives it.
    fn controller(&mut self) -> Result<u32>;
    /// Whether the controller refuses writes to the memory's identity chips.
    fn identity_is_protected(&mut self) -> Result<bool>;
    /// None when nobody answered.
    fn transfer(&mut self, t: Transfer) -> Result<Option<u8>>;
    fn now(&self) -> Instant { Instant::now() }
    fn wait(&mut self, time: Duration) { std::thread::sleep(time); }
}

/// May these bytes go to this register? The whole list of what may be written.
fn may_write(at: Place, register: u16, bytes: &[u8]) -> bool {
    match (at, register, bytes) {
        // At the address both sticks share, only the move.
        (Place::Start, SLOT, [slot]) => Place::STICKS.iter().any(|p| p.slot() == Some(*slot)),
        (Place::Start, MOVE_TO, [to]) => Place::STICKS.iter().any(|p| p.address() << 1 == *to),
        (Place::Start, ..) => false,
        (_, DIRECT, [0 | 1]) => true,
        (_, EFFECT, [4 | 5]) => true, // spectrum and wave, the two that need no colour
        (_, SPEED, [0..=4]) => true,
        (_, DIRECTION, [0 | 1]) => true,
        (_, APPLY, [1]) => true, // 0xAA here would save for good
        (_, COLOURS..=0x8115, [_, _, _]) => (register - COLOURS) % 3 == 0,
        _ => false,
    }
}

/// What a named chip may be asked. The same registers, one at a time.
fn may_read(at: Place, register: u16) -> bool {
    at != Place::Start && matches!(register, DIRECT..=DIRECTION | COLOURS..=0x8117)
}

/// What a command is for. Only a colour he asked for may write to a light chip or give it an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum For {
    Look,
    Colour,
}

/// Every rule is checked here, on every use. It lives for one command, and so does the driver's handle inside it.
pub struct Guard<W: Wires> {
    wires: W,
    what_for: For,
    counted: Vec<Place>,
    named: Vec<Place>,
}

impl<W: Wires> Guard<W> {
    /// The caller holds the lock that every hardware tool shares, for as long as this lives.
    /// `named` is which chips already gave their name to this same run of the program.
    pub fn new(mut wires: W, named: &[Place], what_for: For) -> Result<Guard<W>> {
        let controller = wires.controller()?;
        if controller != CONTROLLER {
            return Err(format!("this PC's memory wires are {controller:08X}, not the ones this was written for, so nothing was touched"));
        }
        if !wires.identity_is_protected()? {
            return Err("SPD Write Disable is off, so the memory's identity chips aren't protected. Nothing was touched. It's switched on in the BIOS".into());
        }
        Ok(Guard { wires, what_for, counted: Vec::new(), named: named.to_vec() })
    }

    pub fn named(&self) -> &[Place] {
        &self.named
    }

    fn send(&mut self, at: Place, what: What) -> Result<Option<u8>> {
        self.wires.transfer(Transfer { at, what }).map_err(|e| format!("at {:#04X}: {e}", at.address()))
    }

    fn must(&mut self, at: Place, what: What) -> Result<u8> {
        self.send(at, what)?.ok_or_else(|| format!("the chip at {:#04X} stopped answering", at.address()))
    }

    /// Reads one byte, and changes nothing.
    pub fn anyone_at(&mut self, at: Place) -> Result<bool> {
        Ok(self.send(at, What::Listen)?.is_some())
    }

    /// Only reads. A light chip answers 0 to 15 in order. It stops at the first wrong one, and says what came.
    pub fn count(&mut self, at: Place) -> Result<Vec<u8>> {
        let mut said = Vec::new();
        for i in 0..16 {
            let Some(b) = self.send(at, What::Read(0xA0 + i))? else { break };
            said.push(b);
            if b != i {
                break;
            }
        }
        self.counted.retain(|p| *p != at);
        if said.iter().copied().eq(0..16) {
            self.counted.push(at);
        }
        Ok(said)
    }

    /// There, and counts to 15. It's asked again in every command.
    pub fn is_light_chip(&mut self, at: Place) -> Result<bool> {
        Ok(self.anyone_at(at)? && self.count(at)?.len() == 16 && self.counted.contains(&at))
    }

    /// The first thing that writes: it has to say which register it wants. So only a chip that has counted gets it.
    pub fn check_name(&mut self, at: Place) -> Result<()> {
        if !self.counted.contains(&at) {
            return Err(format!("nothing at {:#04X} has shown it's a light chip", at.address()));
        }
        if self.named.contains(&at) {
            return Ok(());
        }
        let mut name = Vec::new();
        for i in 0..16 {
            self.must(at, What::Point(NAME_AT + i))?;
            name.push(self.must(at, What::Read(0x81))?);
        }
        if name[..15] != NAME[..] {
            let name = String::from_utf8_lossy(&name).replace(|c: char| c.is_control(), " ");
            return Err(format!("the chip at {:#04X} calls itself \"{}\", not the one this was written for, so nothing was set", at.address(), name.trim()));
        }
        self.named.push(at);
        Ok(())
    }

    fn proven(&self, at: Place) -> Result<()> {
        if self.counted.contains(&at) && self.named.contains(&at) {
            return Ok(());
        }
        Err(format!("the chip at {:#04X} hasn't been checked", at.address()))
    }

    pub fn write(&mut self, at: Place, register: u16, bytes: &[u8]) -> Result<()> {
        if self.what_for == For::Look {
            return Err("a look may not write anything".into());
        }
        self.proven(at)?;
        let what = match *bytes {
            _ if !may_write(at, register, bytes) => return Err(format!("{bytes:02X?} may not go to {register:#06X} at {:#04X}", at.address())),
            [one] => What::Write(one),
            [r, b, g] => What::WriteThree([r, b, g]),
            _ => return Err("one byte or three".into()),
        };
        self.must(at, What::Point(register))?;
        self.must(at, what).map(drop)
    }

    pub fn read(&mut self, at: Place, register: u16) -> Result<u8> {
        self.proven(at)?;
        if !may_read(at, register) {
            return Err(format!("{register:#06X} may not be read at {:#04X}", at.address()));
        }
        self.must(at, What::Point(register))?;
        self.must(at, What::Read(0x81))
    }

    fn identify(&mut self, at: Place) -> Result<()> {
        if !self.is_light_chip(at)? {
            return Err(format!("no light chip answers at {:#04X}, so the memory lights stopped", at.address()));
        }
        self.check_name(at)
    }

    /// The address write may take effect before the chip can answer again. The 200 ms is
    /// our limit. Repeat only the receive-byte probe, only on no response, never on a bus error.
    ///
    /// Decision: the 200 ms is how long it keeps asking, not how old an answer may be. A wait can run over, so the last probe can
    /// come later than that, and its answer still counts. It has to pass the count and the name like any other before anything is
    /// written to it. Refusing it would leave a good move half done, with the second stick still at the shared address.
    fn wait_for_move(&mut self, to: Place) -> Result<()> {
        let until = self.wires.now() + Duration::from_millis(200);
        loop {
            if self.anyone_at(to)? {
                self.count(to)?;
                return self.check_name(to);
            }
            let left = until.saturating_duration_since(self.wires.now());
            if left.is_zero() {
                return Err(format!("the memory light didn't answer at {:#04X} after the move", to.address()));
            }
            self.wires.wait(left.min(Duration::from_millis(5)));
        }
    }

    /// Return true if the old colours can no longer be trusted. Only one interrupted state is ours:
    /// the first stick at its own address and the second still at the shared address.
    ///
    /// Decision: a look stops here when they aren't both at their own addresses. Moving them is a write, and only a colour he asked
    /// for may do that.
    pub fn prove_sticks(&mut self) -> Result<bool> {
        let first = self.anyone_at(Place::First)?;
        let second = self.anyone_at(Place::Second)?;
        if second {
            if !first {
                return Err("only the second memory light answers at its own address, so neither was moved".into());
            }
            for at in Place::STICKS {
                self.identify(at)?;
            }
            return Ok(false);
        }
        // A different arrangement invalidates every name from an earlier command.
        self.named.clear();
        self.counted.clear();
        if self.what_for == For::Look {
            return Err("the memory lights can't be read until they've been given a colour".into());
        }
        for to in Place::STICKS {
            if first && to == Place::First {
                self.identify(to)?;
                continue;
            }
            self.identify(Place::Start)?;
            if self.anyone_at(to)? {
                return Err(format!("something answered at {:#04X} before the move, so the memory lights stopped", to.address()));
            }
            self.write(Place::Start, SLOT, &[to.slot().expect("a stick has a slot")])?;
            let moved = self.write(Place::Start, MOVE_TO, &[to.address() << 1]);
            // Even a lost reply can mean the address changed. A shared answer can't identify either
            // individual chip. Prove the new address before doing anything else on the bus.
            self.named.retain(|&p| p != Place::Start && p != to);
            self.counted.retain(|&p| p != Place::Start && p != to);
            moved?;
            self.wait_for_move(to)?;
        }
        Ok(true)
    }
}

#[cfg(test)]
#[path = "guard_tests.rs"]
mod tests;
