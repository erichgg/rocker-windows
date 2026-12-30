//! Logitech G502 X over HID++ 2.0. Written from protocol facts in Solaar and libratbag; no code copied.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::error::{Error, Result};
use crate::hid::{self, HidInfo, ReportPort};
use crate::session::still_wanted;

/// Tags our requests so the answers can be told apart from another program's.
const SOFTWARE_ID: u8 = 0x0B;

const DPI: u16 = 0x2201;
const REPORT_RATE: u16 = 0x8060;
pub(crate) const ONBOARD: u16 = 0x8100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The mouse's own memory decides DPI and buttons.
    Onboard,
    /// A program decides, until the mouse loses power.
    Software,
    Unknown(u8),
}

pub struct Mouse {
    port: Box<dyn ReportPort>,
    features: RefCell<HashMap<u16, u8>>,
}

pub(crate) fn supports(h: &HidInfo) -> bool {
    h.vid == 0x046D && h.pid == 0xC099 && h.page == 0xFF00 && h.usage == 0x0002
        && h.input_len >= 20 && h.output_len >= 20
}

impl Mouse {
    pub fn open(hids: &[HidInfo]) -> Result<Mouse> {
        let info = hids
            .iter()
            .find(|h| supports(h))
            .ok_or_else(|| Error::NotFound("G502 X not found; is it plugged in?".into()))?;
        Ok(Mouse::with_port(hid::open_stream(info)?))
    }

    pub fn with_port(port: Box<dyn ReportPort>) -> Mouse {
        Mouse { port, features: RefCell::default() }
    }

    pub(crate) fn call_once(&self, index: u8, function: u8, params: &[u8]) -> Result<Vec<u8>> {
        let tag = (function << 4) | SOFTWARE_ID;
        let mut msg = vec![0x11, 0xFF, index, tag];
        msg.extend_from_slice(params);
        self.port.write(&msg)?;
        let deadline = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < deadline {
            let Some(r) = self.port.read(300)? else { continue };
            if r.len() < 20 {
                continue;
            }
            if r[2] == index && r[3] == tag {
                return Ok(r[4..].to_vec());
            }
            if r[2] == 0xFF && r[3] == index && r[4] == tag {
                return Err(Error::Refused(format!(
                    "the mouse refused feature index {index}, function {function}: error {:#x}",
                    r[5]
                )));
            }
        }
        Err(Error::Timeout(format!("the mouse didn't answer feature index {index}, function {function}")))
    }

    /// One retry on a timeout. On a busy PC a write to this mouse took over a second once (25 Dec 2026).
    /// Not for memory writes: sending the same chunk twice would shift everything after it.
    fn call(&self, index: u8, function: u8, params: &[u8]) -> Result<Vec<u8>> {
        still_wanted()?;
        match self.call_once(index, function, params) {
            Err(Error::Timeout(_)) => {
                still_wanted()?;
                let answer = self.call_once(index, function, params);
                // A late answer to the first try would look like the answer to the next question.
                while self.port.read(50)?.is_some() {}
                answer
            }
            other => other,
        }
    }

    pub(crate) fn index(&self, feature: u16) -> Result<u8> {
        if let Some(&i) = self.features.borrow().get(&feature) {
            return Ok(i);
        }
        let i = self.call(0, 0, &feature.to_be_bytes())?[0];
        if i == 0 {
            return Err(Error::Invalid(format!("the mouse has no feature {feature:#06x}")));
        }
        self.features.borrow_mut().insert(feature, i);
        Ok(i)
    }

    pub(crate) fn feature(&self, feature: u16, function: u8, params: &[u8]) -> Result<Vec<u8>> {
        self.call(self.index(feature)?, function, params)
    }

    pub fn mode(&self) -> Result<Mode> {
        Ok(match self.feature(ONBOARD, 2, &[])?[0] {
            1 => Mode::Onboard,
            2 => Mode::Software,
            other => Mode::Unknown(other),
        })
    }

    /// The sector of the stored profile it's on. It means nothing while a program is driving the mouse.
    pub fn current_profile(&self) -> Result<u16> {
        let a = self.feature(ONBOARD, 4, &[])?;
        Ok(u16::from_be_bytes([a[0], a[1]]))
    }

    pub fn set_mode(&self, mode: Mode) -> Result<()> {
        let byte = match mode {
            Mode::Onboard => 1,
            Mode::Software => 2,
            Mode::Unknown(b) => return Err(Error::Invalid(format!("mode {b} isn't one this program sets"))),
        };
        self.feature(ONBOARD, 1, &[byte]).map(|_| ())
    }

    pub fn dpi(&self) -> Result<u16> {
        let r = self.feature(DPI, 2, &[0])?;
        Ok(u16::from_be_bytes([r[1], r[2]]))
    }

    pub fn set_dpi(&self, dpi: u16) -> Result<()> {
        let [hi, lo] = dpi.to_be_bytes();
        self.feature(DPI, 3, &[0, hi, lo]).map(|_| ())
    }

    /// Lowest, highest, and step.
    pub fn dpi_range(&self) -> Result<(u16, u16, u16)> {
        let r = self.feature(DPI, 1, &[0])?;
        let v: Vec<u16> = r[1..7].chunks(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect();
        // A middle value of 0xE000 + n means "every n from the first to the last".
        if v[1] >> 13 == 0b111 && v[2] > v[0] {
            Ok((v[0], v[2], v[1] & 0x1FFF))
        } else {
            Err(Error::Refused("the mouse described its DPI range in a way this program doesn't know".into()))
        }
    }

    pub fn rate(&self) -> Result<u16> {
        let ms = self.feature(REPORT_RATE, 1, &[])?[0];
        1000u16.checked_div(ms as u16).ok_or_else(|| Error::Refused("the mouse reported a polling rate of zero".into()))
    }

    /// Every rate it can do, fastest first.
    pub fn rates(&self) -> Result<Vec<u16>> {
        let mask = self.feature(REPORT_RATE, 0, &[])?[0];
        Ok((0..8).filter(|i| mask & (1 << i) != 0).map(|i| 1000 / (i + 1)).collect())
    }

    pub fn set_rate(&self, hz: u16) -> Result<()> {
        let rates = self.rates()?;
        if !rates.contains(&hz) {
            return Err(Error::Invalid(crate::onboard::rate_message(&rates)));
        }
        self.feature(REPORT_RATE, 2, &[(1000 / hz) as u8]).map(|_| ())
    }
}
