//! The mouse's own memory, as bytes. Nothing here talks to the mouse: it turns a stored profile into
//! readable settings and back, so a change can be shown before anything is written.
//!
//! A profile is one sector: polling interval, default and shift DPI slots, five DPI levels, then four
//! bytes per button from byte 32, and a checksum in the last two bytes.

use crate::error::{Error, Result};

const BUTTONS_AT: usize = 32;
pub const LEVELS: usize = 5;

/// The G502 X's buttons in the order its memory lists them, named by what they do from the factory.
pub const BUTTONS: [&str; 11] = [
    "left", "right", "middle", "back", "dpi-shift", "forward", "tilt-left", "tilt-right", "profile", "dpi-up", "dpi-down",
];

/// CRC-CCITT starting at 0xFFFF. It matches all five profiles and the directory read from this mouse.
pub fn checksum(body: &[u8]) -> u16 {
    body.iter().fold(0xFFFF, |crc, &b| {
        (0..8).fold(crc ^ (b as u16) << 8, |c, _| if c & 0x8000 != 0 { c << 1 ^ 0x1021 } else { c << 1 })
    })
}

fn seal(sector: &mut [u8]) {
    let end = sector.len() - 2;
    let sum = checksum(&sector[..end]);
    sector[end..].copy_from_slice(&sum.to_be_bytes());
}

pub fn intact(sector: &[u8]) -> bool {
    sector.len() > BUTTONS_AT + BUTTONS.len() * 4 + 2 && {
        let (body, sum) = sector.split_at(sector.len() - 2);
        checksum(body).to_be_bytes() == sum
    }
}

fn check_intact(sector: &[u8]) -> Result<()> {
    if intact(sector) {
        Ok(())
    } else {
        Err(Error::Invalid("Rocker couldn’t verify the profile on the mouse. Nothing was changed".into()))
    }
}

/// All five slots; 0 and 0xFFFF both mean unused.
fn slots(sector: &[u8]) -> [u16; LEVELS] {
    std::array::from_fn(|i| u16::from_le_bytes([sector[3 + i * 2], sector[4 + i * 2]]))
}

fn used(dpi: u16) -> bool {
    dpi != 0 && dpi != 0xFFFF
}

/// What a button does. The four bytes are kept, so an action this program can't name survives untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Action(pub [u8; 4]);

const NAMED: [(&str, [u8; 4]); 28] = [
    ("disabled", [0xFF; 4]),
    ("left", [0x80, 1, 0, 0x01]),
    ("right", [0x80, 1, 0, 0x02]),
    ("middle", [0x80, 1, 0, 0x04]),
    ("back", [0x80, 1, 0, 0x08]),
    ("forward", [0x80, 1, 0, 0x10]),
    ("tilt-left", [0x90, 0x01, 0, 0]),
    ("tilt-right", [0x90, 0x02, 0, 0]),
    ("dpi-up", [0x90, 0x03, 0, 0]),
    ("dpi-down", [0x90, 0x04, 0, 0]),
    ("dpi-cycle", [0x90, 0x05, 0, 0]),
    ("dpi-default", [0x90, 0x06, 0, 0]),
    ("dpi-shift", [0x90, 0x07, 0, 0]),
    ("profile-next", [0x90, 0x08, 0, 0]),
    ("profile-previous", [0x90, 0x09, 0, 0]),
    ("profile-cycle", [0x90, 0x0A, 0, 0]),
    ("scroll-down", [0x90, 0x10, 0, 0]),
    ("scroll-up", [0x90, 0x11, 0, 0]),
    // Media keys, by their numbers in the USB HID consumer page.
    ("play-pause", [0x80, 3, 0, 0xCD]),
    ("next-track", [0x80, 3, 0, 0xB5]),
    ("previous-track", [0x80, 3, 0, 0xB6]),
    ("stop", [0x80, 3, 0, 0xB7]),
    ("mute", [0x80, 3, 0, 0xE2]),
    ("volume-up", [0x80, 3, 0, 0xE9]),
    ("volume-down", [0x80, 3, 0, 0xEA]),
    ("calculator", [0x80, 3, 0x01, 0x92]),
    ("browser-back", [0x80, 3, 0x02, 0x24]),
    ("browser-forward", [0x80, 3, 0x02, 0x25]),
];

const MODIFIERS: [(&str, u8); 4] = [("ctrl", 1), ("shift", 2), ("alt", 4), ("win", 8)];

/// Keys with a name, by their numbers in the USB HID keyboard page. Letters, digits, and F keys are worked out.
const KEYS: [(&str, u8); 29] = [
    ("enter", 0x28), ("esc", 0x29), ("backspace", 0x2A), ("tab", 0x2B), ("space", 0x2C), ("minus", 0x2D),
    ("equals", 0x2E), ("left-bracket", 0x2F), ("right-bracket", 0x30), ("backslash", 0x31), ("semicolon", 0x33),
    ("quote", 0x34), ("backtick", 0x35), ("comma", 0x36), ("period", 0x37), ("slash", 0x38), ("caps-lock", 0x39),
    ("print-screen", 0x46), ("pause", 0x48), ("insert", 0x49), ("home", 0x4A), ("page-up", 0x4B), ("delete", 0x4C),
    ("end", 0x4D), ("page-down", 0x4E), ("right-arrow", 0x4F), ("left-arrow", 0x50), ("down-arrow", 0x51), ("up-arrow", 0x52),
];

fn key_code(name: &str) -> Option<u8> {
    match name.as_bytes() {
        [c @ b'a'..=b'z'] => return Some(c - b'a' + 0x04),
        [b'0'] => return Some(0x27),
        [c @ b'1'..=b'9'] => return Some(c - b'1' + 0x1E),
        _ => {}
    }
    match name.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        Some(n @ 1..=12) => Some(0x3A + n - 1),
        Some(n @ 13..=24) => Some(0x68 + n - 13),
        _ => KEYS.iter().find(|(k, _)| *k == name).map(|(_, code)| *code),
    }
}

fn key_name(code: u8) -> Option<String> {
    Some(match code {
        0x04..=0x1D => ((b'a' + code - 0x04) as char).to_string(),
        0x1E..=0x26 => ((b'1' + code - 0x1E) as char).to_string(),
        0x27 => "0".to_string(),
        0x3A..=0x45 => format!("f{}", code - 0x3A + 1),
        0x68..=0x73 => format!("f{}", code - 0x68 + 13),
        _ => KEYS.iter().find(|(_, c)| *c == code)?.0.to_string(),
    })
}

impl Action {
    /// A name from `names()`, or a key with any modifiers, like "ctrl+shift+t" or "f13".
    pub fn parse(text: &str) -> Result<Action> {
        let text = text.trim().to_ascii_lowercase();
        if let Some((_, bytes)) = NAMED.iter().find(|(n, _)| *n == text) {
            return Ok(Action(*bytes));
        }
        let unknown = || Error::Invalid(format!("no button action called \"{text}\""));
        let mut parts: Vec<&str> = text.split('+').collect();
        let key = key_code(parts.pop().unwrap_or_default()).ok_or_else(unknown)?;
        let mut held = 0;
        for part in parts {
            held |= MODIFIERS.iter().find(|(m, _)| *m == part).ok_or_else(unknown)?.1;
        }
        Ok(Action([0x80, 2, held, key]))
    }

    pub fn names() -> impl Iterator<Item = &'static str> {
        NAMED.iter().map(|(n, _)| *n)
    }

    pub fn name(&self) -> String {
        if let Some((n, _)) = NAMED.iter().find(|(_, b)| *b == self.0) {
            return n.to_string();
        }
        if let [0x80, 2, held, code] = self.0
            && held < 16
            && let Some(key) = key_name(code)
        {
            let held = MODIFIERS.iter().filter(|(_, bit)| held & bit != 0).map(|(m, _)| format!("{m}+"));
            return held.collect::<String>() + &key;
        }
        format!("unknown ({})", crate::error::hex(&self.0))
    }
}

/// One stored profile in readable form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub rate: Option<u16>,
    pub levels: Vec<u16>,
    pub default_dpi: Option<u16>,
    pub shift_dpi: Option<u16>,
    pub buttons: Vec<Action>,
}

impl Profile {
    pub fn read(sector: &[u8]) -> Profile {
        let slots = slots(sector);
        let at = |i: u8| slots.get(i as usize).copied().filter(|&d| used(d));
        Profile {
            rate: 1000u16.checked_div(sector[0] as u16),
            levels: slots.into_iter().filter(|&d| used(d)).collect(),
            default_dpi: at(sector[1]),
            shift_dpi: at(sector[2]),
            buttons: (0..BUTTONS.len()).map(|i| Action(button(sector, i))).collect(),
        }
    }
}

fn button(sector: &[u8], i: usize) -> [u8; 4] {
    std::array::from_fn(|n| sector[BUTTONS_AT + i * 4 + n])
}

/// What to change in a stored profile. Anything left out stays as it is.
#[derive(Debug, Clone, Default)]
pub struct Change {
    pub rate: Option<u16>,
    pub levels: Option<Vec<u16>>,
    pub default_dpi: Option<u16>,
    pub shift_dpi: Option<u16>,
    /// Button number and what it should do.
    pub buttons: Vec<(usize, Action)>,
}

/// What the mouse says it can do, so a change it can't keep is refused before it's shown.
#[derive(Debug, Clone)]
pub struct Limits {
    pub rates: Vec<u16>,
    /// Lowest, highest, and step.
    pub dpi: (u16, u16, u16),
}

impl Limits {
    fn check_dpi(&self, dpi: u16) -> Result<()> {
        let (lo, hi, step) = self.dpi;
        if (lo..=hi).contains(&dpi) && (dpi - lo) % step.max(1) == 0 {
            Ok(())
        } else {
            Err(Error::Invalid(format!("{dpi} DPI won't work; this mouse stores {lo} to {hi} in steps of {step}")))
        }
    }
}

pub fn button_number(name: &str) -> Result<usize> {
    BUTTONS
        .iter()
        .position(|b| *b == name)
        .ok_or_else(|| Error::Invalid(format!("no button called \"{name}\"; there's {}", BUTTONS.join(", "))))
}

pub(crate) fn rate_message(rates: &[u16]) -> String {
    let choices = rates.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
    format!("Choose a polling rate of {choices} Hz")
}

/// The sector with the change made and a fresh checksum.
pub fn apply(sector: &[u8], change: &Change, limits: &Limits) -> Result<Vec<u8>> {
    check_intact(sector)?;
    let before = Profile::read(sector);
    let mut out = sector.to_vec();
    if let Some(hz) = change.rate {
        if !limits.rates.contains(&hz) {
            return Err(Error::Invalid(rate_message(&limits.rates)));
        }
        out[0] = (1000 / hz) as u8;
    }
    if let Some(levels) = &change.levels {
        if levels.is_empty() || levels.len() > LEVELS {
            return Err(Error::Invalid(format!("the mouse holds one to {LEVELS} DPI levels")));
        }
        levels.iter().try_for_each(|&d| limits.check_dpi(d))?;
        if (1..levels.len()).any(|i| levels[..i].contains(&levels[i])) {
            return Err(Error::Invalid("the same DPI level is listed twice".into()));
        }
        for i in 0..LEVELS {
            let dpi = levels.get(i).copied().unwrap_or(0); // 0 is how an unused slot is stored
            out[3 + i * 2..5 + i * 2].copy_from_slice(&dpi.to_le_bytes());
        }
    }
    // The default and shift DPI are stored as slot numbers, so new levels can move what they point at.
    let now = slots(&out);
    let place = |asked: Option<u16>, old: Option<u16>, what: &str| match asked.or(old.filter(|_| change.levels.is_some())) {
        None => Ok(None),
        Some(dpi) => now.iter().position(|&s| s == dpi && used(s)).map(|i| Some(i as u8)).ok_or_else(|| {
            let levels: Vec<String> = now.iter().filter(|&&d| used(d)).map(u16::to_string).collect();
            Error::Invalid(format!("the {what} DPI has to be one of the levels ({}); {dpi} isn't", levels.join(", ")))
        }),
    };
    if let Some(i) = place(change.default_dpi, before.default_dpi, "default")? {
        out[1] = i;
    }
    if let Some(i) = place(change.shift_dpi, before.shift_dpi, "shift")? {
        out[2] = i;
    }
    for &(i, action) in &change.buttons {
        out[BUTTONS_AT + i * 4..BUTTONS_AT + 4 + i * 4].copy_from_slice(&action.0);
    }
    if !change.buttons.is_empty() {
        left_click_stays(&out)?;
    }
    seal(&mut out);
    Ok(out)
}

/// The sector with this DPI as the default, replacing the nearest level. Same result as desk.py.
pub fn with_default_dpi(sector: &[u8], dpi: u16, limits: &Limits) -> Result<Vec<u8>> {
    check_intact(sector)?;
    limits.check_dpi(dpi)?;
    let slots = slots(sector);
    let nearest = (0..LEVELS)
        .filter(|&i| used(slots[i]))
        .min_by_key(|&i| slots[i].abs_diff(dpi))
        .ok_or_else(|| Error::Invalid("the stored profile has no DPI levels".into()))?;
    let mut out = sector.to_vec();
    out[1] = nearest as u8;
    out[3 + nearest * 2..5 + nearest * 2].copy_from_slice(&dpi.to_le_bytes());
    seal(&mut out);
    Ok(out)
}

/// Everything he can choose in a stored profile, with the levels by place, so two can be the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choices {
    pub rate: u16,
    pub levels: [u16; LEVELS],
    /// Which level it starts on, and which one the thumb trigger holds.
    pub start: usize,
    pub shift: usize,
    pub buttons: [Action; BUTTONS.len()],
}

impl Choices {
    pub fn read(sector: &[u8]) -> Choices {
        Choices {
            rate: 1000u16.checked_div(sector[0] as u16).unwrap_or(0),
            levels: slots(sector),
            start: sector[1] as usize,
            shift: sector[2] as usize,
            buttons: std::array::from_fn(|i| Action(button(sector, i))),
        }
    }

    /// This sector with only what differs from `was` changed. Two profiles that aren't quite the same both
    /// keep the rest of theirs.
    pub fn write(&self, was: &Choices, sector: &[u8], limits: &Limits) -> Result<Vec<u8>> {
        check_intact(sector)?;
        let mut out = sector.to_vec();
        if self.rate != was.rate {
            if !limits.rates.contains(&self.rate) {
                return Err(Error::Invalid(rate_message(&limits.rates)));
            }
            out[0] = (1000 / self.rate) as u8;
        }
        for (i, dpi) in self.levels.into_iter().enumerate().filter(|(i, dpi)| *dpi != was.levels[*i]) {
            limits.check_dpi(dpi)?;
            out[3 + i * 2..5 + i * 2].copy_from_slice(&dpi.to_le_bytes());
        }
        for (at, now, old) in [(1, self.start, was.start), (2, self.shift, was.shift)] {
            if now != old {
                if now >= LEVELS {
                    return Err(Error::Invalid(format!("there's no DPI level {}", now + 1)));
                }
                out[at] = now as u8;
            }
        }
        for (i, action) in self.buttons.iter().enumerate().filter(|(i, a)| **a != was.buttons[*i]) {
            out[BUTTONS_AT + i * 4..BUTTONS_AT + 4 + i * 4].copy_from_slice(&action.0);
        }
        left_click_stays(&out)?;
        seal(&mut out);
        Ok(out)
    }
}

/// Without a left click he couldn't press anything to put it back.
fn left_click_stays(sector: &[u8]) -> Result<()> {
    let left = Action::parse("left")?;
    if (0..BUTTONS.len()).all(|i| button(sector, i) != left.0) {
        return Err(Error::Invalid("that leaves no button for left click, so it wasn't saved".into()));
    }
    Ok(())
}

/// The differences in words, for showing before a write.
pub fn differences(before: &[u8], after: &[u8]) -> Vec<String> {
    let (a, b) = (Profile::read(before), Profile::read(after));
    let show = |v: Option<u16>| v.map_or("none".to_string(), |v| v.to_string());
    let list = |v: &[u16]| v.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
    let mut out = Vec::new();
    if a.rate != b.rate {
        out.push(format!("polling rate: {} Hz -> {} Hz", show(a.rate), show(b.rate)));
    }
    if a.levels != b.levels {
        out.push(format!("DPI levels: {} -> {}", list(&a.levels), list(&b.levels)));
    }
    if a.default_dpi != b.default_dpi {
        out.push(format!("default DPI: {} -> {}", show(a.default_dpi), show(b.default_dpi)));
    }
    if a.shift_dpi != b.shift_dpi {
        out.push(format!("shift DPI: {} -> {}", show(a.shift_dpi), show(b.shift_dpi)));
    }
    for (i, name) in BUTTONS.iter().enumerate() {
        if a.buttons[i] != b.buttons[i] {
            out.push(format!("{name} button: {} -> {}", a.buttons[i].name(), b.buttons[i].name()));
        }
    }
    out
}

/// One speed whatever button is pressed: all five levels the same. Filling them all avoids guessing how
/// this mouse treats an empty slot. Every byte outside the rate, slots, and checksum stays as it was.
pub fn one_speed(sector: &[u8], dpi: u16, rate: u16, limits: &Limits) -> Result<Vec<u8>> {
    check_intact(sector)?;
    limits.check_dpi(dpi)?;
    if !limits.rates.contains(&rate) {
        return Err(Error::Invalid(rate_message(&limits.rates)));
    }
    let mut out = sector.to_vec();
    out[0] = (1000 / rate) as u8;
    // The default and shift slots stay on the ones they're on, as long as those exist.
    for i in 1..3 {
        out[i] = if (out[i] as usize) < LEVELS { out[i] } else { 0 };
    }
    for i in 0..LEVELS {
        out[3 + i * 2..5 + i * 2].copy_from_slice(&dpi.to_le_bytes());
    }
    seal(&mut out);
    Ok(out)
}
