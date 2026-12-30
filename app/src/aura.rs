//! ASUS Aura on the motherboard, over USB. Written from protocol facts in OpenRGB; no code copied.
//! Nothing is ever committed, so the board's saved boot lighting never changes.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::hid::{self, HidInfo, ReportPort};
use crate::look::{Colour, Effect};
use crate::session::still_wanted;

/// The order a strip wants its three bytes in. The board can't tell, so he picks what looks right.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Order {
    #[default]
    Rgb,
    Rbg,
    Grb,
    Gbr,
    Brg,
    Bgr,
}

impl Order {
    pub const ALL: [Order; 6] = [Order::Rgb, Order::Rbg, Order::Grb, Order::Gbr, Order::Brg, Order::Bgr];

    pub fn name(self) -> &'static str {
        match self {
            Order::Rgb => "RGB",
            Order::Rbg => "RBG",
            Order::Grb => "GRB",
            Order::Gbr => "GBR",
            Order::Brg => "BRG",
            Order::Bgr => "BGR",
        }
    }

    fn bytes(self, c: Colour) -> [u8; 3] {
        let Colour(r, g, b) = c;
        match self {
            Order::Rgb => [r, g, b],
            Order::Rbg => [r, b, g],
            Order::Grb => [g, r, b],
            Order::Gbr => [g, b, r],
            Order::Brg => [b, r, g],
            Order::Bgr => [b, g, r],
        }
    }
}

/// One lighting channel, as the board describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Channel {
    /// The number that takes a mode.
    effect: u8,
    /// Which 5V addressable header it is, or None for a 12V header.
    header: Option<u8>,
    /// The most LEDs it can drive. A strip ignores what's past its end, so this is always safe to send.
    leds: u8,
}

pub struct Aura {
    port: Box<dyn ReportPort>,
    pub firmware: String,
    pub argb_headers: u8,
    fixed_leds: u8,
    channels: Vec<Channel>,
}

/// The direct-mode number shared by the two 12V headers.
const FIXED: u8 = 0x04;

pub(crate) fn supports(h: &HidInfo) -> bool {
    h.vid == 0x0B05 && h.pid == 0x19AF && h.page == 0xFF72
        && h.input_len >= 64 && h.output_len >= 65
}

impl Aura {
    pub fn open(hids: &[HidInfo]) -> Result<Aura> {
        let info = hids
            .iter()
            .find(|h| supports(h))
            .ok_or_else(|| Error::NotFound("the board's Aura controller wasn't found".into()))?;
        Aura::with_port(hid::open_stream(info)?)
    }

    pub fn with_port(port: Box<dyn ReportPort>) -> Result<Aura> {
        still_wanted()?;
        let name = ask(&*port, 0x82, |r| r[1] == 0x02)?;
        let name = &name[2..18];
        let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
        let firmware = String::from_utf8_lossy(&name[..end]).into_owned();
        still_wanted()?;
        let table = ask(&*port, 0xB0, |r| r[1] == 0x30)?;
        let channels = layout(&*port)?;
        let headers = channels.iter().filter(|c| c.header.is_some()).count() as u8;
        // Without the board's own description, a colour could go to the wrong lights.
        if headers != table[4 + 0x02] || headers > FIXED {
            return Err(Error::Invalid(format!(
                "the board says it has {} addressable headers but described {headers}, so it was left alone",
                table[4 + 0x02]
            )));
        }
        Ok(Aura { firmware, argb_headers: headers, fixed_leds: table[4 + 0x1B], channels, port })
    }

    /// Paint every channel one colour. The board never answers this, so there's nothing to check.
    /// `arm` first puts each channel in direct mode, which it stays in until the board restarts or
    /// another program changes it.
    pub fn set_colour(&self, c: Colour, orders: &[Order], arm: bool) -> Result<()> {
        self.known()?;
        if arm {
            for channel in &self.channels {
                self.port.write(&[0xEC, 0x35, channel.effect, 0x00, 0x00, 0xFF])?; // 0xFF: direct mode, temporary
            }
        }
        // The two 12V headers share one direct channel, however many effect channels they have.
        self.paint(FIXED, self.fixed_leds, Order::Rgb.bytes(c))?;
        for channel in &self.channels {
            if let Some(h) = channel.header {
                self.paint(h, channel.leds, orders.get(h as usize).copied().unwrap_or_default().bytes(c))?;
            }
        }
        Ok(())
    }

    /// Give every channel one of the board's own effects. Not seen on the real board yet: the numbers and the
    /// colour's layout are OpenRGB's. OpenRGB saves them to the board too (0x3F), and this never does.
    pub fn set_effect(&self, effect: &Effect, orders: &[Order]) -> Result<()> {
        self.known()?;
        let (mode, colour) = match effect {
            Effect::Breathing(cs) if cs.len() == 1 => (2, Some(cs[0])),
            Effect::Breathing(_) => return Err(Error::Invalid("the board breathes in one colour, so give it one".into())),
            Effect::Spectrum => (4, None),
            Effect::Wave(..) => (5, None),
            other => return Err(Error::Invalid(format!("the board has no {} of its own", other.name()))),
        };
        let mut first = 0; // each channel's place in the list of colours
        for channel in &self.channels {
            self.port.write(&[0xEC, 0x35, channel.effect, 0x00, 0x00, mode])?;
            let count = if channel.header.is_some() { 1 } else { channel.leds.min(16) } as usize;
            if let Some(c) = colour
                && first + count <= 16
            {
                let order = channel.header.map_or(Order::Rgb, |h| orders.get(h as usize).copied().unwrap_or_default());
                let mask = (((1u32 << count) - 1) << first) as u16;
                let mut msg = vec![0xEC, 0x36, (mask >> 8) as u8, mask as u8, 0x00];
                msg.resize(5 + first * 3, 0);
                (0..count).for_each(|_| msg.extend(order.bytes(c)));
                self.port.write(&msg)?;
            }
            first += count;
        }
        Ok(())
    }

    /// The commands are the ones for this firmware family only.
    fn known(&self) -> Result<()> {
        if self.firmware.starts_with("AULA3-AR32") {
            return Ok(());
        }
        Err(Error::Invalid(format!("board firmware {} isn't the one this was written for, so it was left alone", self.firmware)))
    }

    fn paint(&self, direct: u8, leds: u8, colour: [u8; 3]) -> Result<()> {
        for start in (0..leds).step_by(20) {
            let n = (leds - start).min(20);
            let last = if start + n >= leds { 0x80 } else { 0 };
            let mut msg = vec![0xEC, 0x40, last | direct, start, n];
            (0..n).for_each(|_| msg.extend(colour));
            self.port.write(&msg)?;
        }
        Ok(())
    }
}

/// Ask what each channel is. On this board (AULA3-AR32-0304, read 26 Dec 2026) 0 and 1 are its 12V headers
/// and 2 to 4 are its 5V headers. Assuming 0 to 2 left the third 5V header playing its own effect.
fn layout(port: &dyn ReportPort) -> Result<Vec<Channel>> {
    let mut out = Vec::new();
    for effect in 0..16 {
        still_wanted()?; // not between the question and its answer
        port.write(&[0xEC, 0x31, effect])?;
        let r = ask(port, 0xB1, |r| r[1] == 0x31 && r[2] == effect)?;
        let header = match r[3] & 0xF0 {
            0x10 => None,
            0x20 => Some(r[3] & 0x0F),
            _ => break, // 0 ends the list
        };
        out.push(Channel { effect, header, leds: r[5] });
    }
    Ok(out)
}

fn ask(port: &dyn ReportPort, cmd: u8, mine: impl Fn(&[u8]) -> bool) -> Result<Vec<u8>> {
    port.write(&[0xEC, cmd])?;
    for _ in 0..5 {
        if let Some(r) = port.read(500)?
            && r.len() >= 64
            && mine(&r)
        {
            return Ok(r);
        }
    }
    Err(Error::Timeout(format!("the board didn't answer {cmd:#x}")))
}
