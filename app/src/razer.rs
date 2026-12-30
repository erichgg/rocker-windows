//! Razer keyboard and mousemat. Written from protocol facts in openrazer and OpenRGB; no code copied.
//! Every write says "don't store", so nothing here changes what the device does after a power cut.

use std::thread::sleep;
use std::time::Duration;

use crate::error::{Error, Result};
use crate::hid::{self, FeaturePort, HidInfo};
use crate::keys::COLUMNS;
use crate::look::{Colour, Direction, Effect, LightId, Speed};
use crate::session::still_wanted;

const VENDOR: u16 = 0x1532;
const DONT_STORE: u8 = 0x00;

struct Model {
    pid: u16,
    transaction: u8,
    /// Zones to write. The last one is the zone that answers reads.
    zones: &'static [u8],
}

fn model(id: LightId) -> Model {
    match id {
        LightId::Keyboard => Model { pid: 0x0293, transaction: 0x1F, zones: &[0x05] },
        LightId::Mousemat => Model { pid: 0x0C02, transaction: 0x3F, zones: &[0x00, 0x04] },
        LightId::Board | LightId::Ram => unreachable!("neither is a Razer device"),
    }
}

pub struct Razer {
    name: &'static str,
    port: Box<dyn FeaturePort>,
    transaction: u8,
    zones: &'static [u8],
}

pub(crate) fn supports(h: &HidInfo, id: LightId) -> bool {
    h.vid == VENDOR && h.pid == model(id).pid && h.feature_len == 91
}

impl Razer {
    pub fn open(id: LightId, hids: &[HidInfo]) -> Result<Razer> {
        let mut tried = None;
        for info in hids.iter().filter(|h| supports(h, id)) {
            let answered = hid::open_feature(info).and_then(|port| {
                let r = Razer::with_port(id, port);
                r.firmware().map(|_| r)
            });
            match answered {
                Ok(r) => return Ok(r),
                Err(e) => tried = Some(e),
            }
        }
        Err(Error::NotFound(match tried {
            None => format!("{} not found; is it plugged in?", id.name()),
            Some(e) => format!("{} is plugged in but didn't answer: {e}", id.name()),
        }))
    }

    /// Whether it's plugged in, without asking it anything.
    pub fn is_here(id: LightId, hids: &[HidInfo]) -> bool {
        hids.iter().any(|h| supports(h, id))
    }

    pub fn with_port(id: LightId, port: Box<dyn FeaturePort>) -> Razer {
        let m = model(id);
        Razer { name: id.name(), port, transaction: m.transaction, zones: m.zones }
    }

    fn main_zone(&self) -> u8 {
        self.zones[self.zones.len() - 1]
    }

    /// Send one 90-byte report and wait for its answer. `size` is the length the device expects, which is
    /// longer than `args` for reads.
    fn command(&self, class: u8, cmd: u8, args: &[u8], size: usize) -> Result<Vec<u8>> {
        let mut r = [0u8; 91]; // byte 0 is the report number
        r[2] = self.transaction;
        r[6] = size as u8;
        r[7] = class;
        r[8] = cmd;
        r[9..9 + args.len()].copy_from_slice(args);
        r[89] = r[3..89].iter().fold(0, |sum, b| sum ^ b);
        still_wanted()?;
        self.port.set(&r)?;
        for _ in 0..60 {
            sleep(Duration::from_millis(5));
            let reply = self.port.get()?;
            // Other programs may be talking to it too, so skip answers to somebody else's question.
            if reply.len() < 91 || reply[7] != class || reply[8] != cmd {
                continue;
            }
            match reply[1] {
                0x02 => return Ok(reply[9..9 + (reply[6] as usize).min(80)].to_vec()),
                0x01 | 0x00 => continue,
                status => {
                    return Err(Error::Refused(format!(
                        "{} refused command {class:02x}/{cmd:02x} {}, status {status:#x}",
                        self.name,
                        crate::error::hex(args)
                    )));
                }
            }
        }
        Err(Error::Timeout(format!("{} didn't answer command {class:02x}/{cmd:02x}", self.name)))
    }

    pub fn firmware(&self) -> Result<String> {
        let v = self.command(0x00, 0x81, &[], 2)?;
        match v[..] {
            [major, minor, ..] => Ok(format!("{major}.{minor}")),
            _ => Err(self.short_answer()),
        }
    }

    fn short_answer(&self) -> Error {
        Error::Refused(format!("{} sent an answer that's too short", self.name))
    }

    /// 0 to 255.
    pub fn brightness(&self) -> Result<u8> {
        let v = self.command(0x0F, 0x84, &[DONT_STORE, self.main_zone(), 0], 3)?;
        v.get(2).copied().ok_or_else(|| self.short_answer())
    }

    pub fn set_brightness(&self, value: u8) -> Result<()> {
        self.command(0x0F, 0x04, &[DONT_STORE, self.main_zone(), value], 3).map(|_| ())
    }

    pub fn set_effect(&self, effect: &Effect) -> Result<()> {
        if let Effect::Painted(p) = effect {
            // Each row on its own, then the effect that shows them.
            for (i, row) in p.rows().iter().enumerate() {
                let mut args = vec![0, 0, i as u8, 0, COLUMNS as u8 - 1];
                args.extend(row);
                self.command(0x0F, 0x03, &args, args.len())?;
            }
            return self.command(0x0F, 0x02, &[0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0], 12).map(|_| ());
        }
        for &zone in self.zones {
            let args = effect_args(zone, effect);
            self.command(0x0F, 0x02, &args, args.len())?;
        }
        Ok(())
    }

    /// It's showing painted keys. It can't say which colours.
    pub fn is_painted(&self) -> Result<bool> {
        let v = self.command(0x0F, 0x82, &[DONT_STORE, self.main_zone()], 12)?;
        Ok(v.get(2) == Some(&8))
    }

    /// The effect running now. Err(Invalid) if it's one this program doesn't know, such as another
    /// program painting key by key.
    pub fn effect(&self) -> Result<Effect> {
        let v = self.command(0x0F, 0x82, &[DONT_STORE, self.main_zone()], 12)?;
        parse_effect(&v).ok_or_else(|| {
            let id = v.get(2).copied().unwrap_or_default();
            Error::Invalid(format!("{} is running effect {id}, which another program set", self.name))
        })
    }
}

fn turn(d: Direction) -> u8 {
    if d == Direction::Right { 1 } else { 2 }
}

/// Lower is faster. 0x28 is what both source projects send, and 0x10 is Razer's own "Fast Wave", as OpenRazer
/// found. 0x50 is half of normal.
fn pace(s: Speed) -> u8 {
    match s {
        Speed::Slow => 0x50,
        Speed::Normal => 0x28,
        Speed::Fast => 0x10,
    }
}

fn effect_args(zone: u8, effect: &Effect) -> Vec<u8> {
    // storage, zone, effect, mode or direction, speed, colour count, then the colours
    let (id, mode, speed, colours): (u8, u8, u8, &[Colour]) = match effect {
        Effect::Off => (0, 0, 0, &[]),
        Effect::Solid(c) => (1, 0, 0, std::slice::from_ref(c)),
        Effect::Breathing(cs) => (2, cs.len() as u8, 0, cs),
        Effect::Spectrum => (3, 0, 0, &[]),
        Effect::Wave(d, s) => (4, turn(*d), pace(*s), &[]),
        Effect::Wheel(d, s) => (10, turn(*d), pace(*s), &[]),
        // Its own three speeds, and 1 is the fast one.
        Effect::Starlight(cs, s) => (7, 0, 3 - *s as u8, cs),
        Effect::Reactive { colour, time } => (5, 0, *time, std::slice::from_ref(colour)),
        Effect::Painted(_) => (8, 0, 0, &[]),
    };
    let mut args = vec![DONT_STORE, zone, id, mode, speed, colours.len() as u8];
    args.extend(colours.iter().flat_map(|c| [c.0, c.1, c.2]));
    args
}

/// The keyboard cuts trailing zeros off its answers and the mousemat pads them, so read a padded copy.
fn parse_effect(reply: &[u8]) -> Option<Effect> {
    let mut v = [0u8; 12];
    let n = reply.len().min(12);
    v[..n].copy_from_slice(&reply[..n]);
    let colour = |i: usize| Colour(v[6 + i * 3], v[7 + i * 3], v[8 + i * 3]);
    let direction = if v[3] == 2 { Direction::Left } else { Direction::Right };
    // The nearest of ours, in case another program picked something in between.
    let speed = match v[4] {
        0..=0x1C => Speed::Fast,
        0x1D..=0x3C => Speed::Normal,
        _ => Speed::Slow,
    };
    Some(match (v[2], v[3]) {
        (0, _) => Effect::Off,
        (1, _) => Effect::Solid(colour(0)),
        (2, _) => Effect::Breathing((0..v[5].min(2) as usize).map(colour).collect()),
        (3, _) => Effect::Spectrum,
        (4, 1 | 2) => Effect::Wave(direction, speed),
        (10, 1 | 2) => Effect::Wheel(direction, speed),
        (7, _) => {
            let speed = Speed::ALL[3 - v[4].clamp(1, 3) as usize];
            Effect::Starlight((0..v[5].min(2) as usize).map(colour).collect(), speed)
        }
        (5, _) => Effect::Reactive { colour: colour(0), time: v[4] },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers read from the real devices on 25 Dec 2026.
    #[test]
    fn reads_what_the_devices_answered() {
        let cyan = Colour(0, 0xDC, 0xFF);
        let red = Colour(255, 0, 0);
        for (hex, want) in [
            ("00050100000100dcff", Effect::Solid(cyan)),
            ("00040100000100dcff000000", Effect::Solid(cyan)),
            ("00050200000100dcff", Effect::Breathing(vec![cyan])),
            ("00040202000200dcffff0000", Effect::Breathing(vec![cyan, red])),
            ("000502000000", Effect::Breathing(vec![])),
            ("0005040128", Effect::Wave(Direction::Right, Speed::Normal)),
            ("0005040228", Effect::Wave(Direction::Left, Speed::Normal)),
            ("000503", Effect::Spectrum),
            ("00050500020100dcff", Effect::Reactive { colour: cyan, time: 2 }),
        ] {
            assert_eq!(parse_effect(&crate::error::unhex(hex).unwrap()), Some(want), "{hex}");
        }
        assert_eq!(parse_effect(&[0, 5, 8]), None);
    }

    /// Not seen on the real keyboard yet: the bytes are OpenRazer's.
    #[test]
    fn starlight_wheel_and_speeds_come_back_as_they_were_sent() {
        let (cyan, red) = (Colour(0, 0xDC, 0xFF), Colour(255, 0, 0));
        for (hex, e) in [
            ("000507000300", Effect::Starlight(vec![], Speed::Slow)),
            ("00050700020100dcff", Effect::Starlight(vec![cyan], Speed::Normal)),
            ("00050700010200dcffff0000", Effect::Starlight(vec![cyan, red], Speed::Fast)),
            ("00050a012800", Effect::Wheel(Direction::Right, Speed::Normal)),
            ("00050a021000", Effect::Wheel(Direction::Left, Speed::Fast)),
            ("000504015000", Effect::Wave(Direction::Right, Speed::Slow)),
        ] {
            assert_eq!(crate::error::hex(&effect_args(5, &e)), hex);
            assert_eq!(parse_effect(&effect_args(5, &e)), Some(e));
        }
    }

    /// The same bytes the devices accepted that night.
    #[test]
    fn sends_the_effect_bytes_the_devices_accepted() {
        let cyan = Colour(0, 0xDC, 0xFF);
        let sent = |e: Effect| crate::error::hex(&effect_args(5, &e));
        assert_eq!(sent(Effect::Breathing(vec![])), "000502000000");
        assert_eq!(sent(Effect::Breathing(vec![cyan])), "00050201000100dcff");
        assert_eq!(sent(Effect::Breathing(vec![cyan, Colour(255, 0, 0)])), "00050202000200dcffff0000");
        assert_eq!(sent(Effect::Wave(Direction::Right, Speed::Normal)), "000504012800");
        assert_eq!(sent(Effect::Spectrum), "000503000000");
        assert_eq!(sent(Effect::Reactive { colour: cyan, time: 2 }), "00050500020100dcff");
    }
}
