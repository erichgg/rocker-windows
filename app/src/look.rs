//! What a light can be told to do, independent of any device.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result, unhex};
use crate::keys::Painting;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LightId {
    Keyboard,
    Mousemat,
    Board,
    Ram,
}

impl LightId {
    pub const ALL: [LightId; 4] = [LightId::Keyboard, LightId::Mousemat, LightId::Board, LightId::Ram];

    pub fn name(self) -> &'static str {
        match self {
            LightId::Keyboard => "keyboard",
            LightId::Mousemat => "mousemat",
            LightId::Board => "board",
            LightId::Ram => "ram",
        }
    }

    /// The board and the memory can't say how bright they are, so each counts as full until it's dimmed from here.
    pub fn start_brightness(self) -> Option<u8> {
        matches!(self, LightId::Board | LightId::Ram).then_some(100)
    }

    pub fn parse(text: &str) -> Result<LightId> {
        LightId::ALL
            .into_iter()
            .find(|l| l.name() == text)
            .ok_or_else(|| Error::Invalid(format!("no light called \"{text}\"; there's keyboard, mousemat, board, and ram")))
    }

    /// The effects this device runs by itself. Read from the devices (Razer command 0F/81) on 25 Dec 2026.
    /// The mousemat also accepts "reactive", but it has no keys to react to, so it isn't offered. The board's
    /// are from OpenRGB, for the same firmware family.
    pub fn effects(self) -> &'static [&'static str] {
        match self {
            LightId::Keyboard => &["off", "solid", "breathing", "wave", "wheel", "spectrum", "starlight", "reactive", "painted"],
            LightId::Mousemat => &["off", "solid", "breathing", "spectrum"],
            LightId::Board => &["off", "solid", "breathing", "wave", "spectrum"],
            // Its own breathing takes a colour the helper has no way to send. See ram/JOIN.md.
            LightId::Ram => &["off", "solid", "wave", "spectrum"],
        }
    }

    /// The ones nobody has seen work on the real device yet. The command line takes them, and the window leaves
    /// them out until `try_effects` is on in the settings file. One that's been seen comes off this list.
    pub fn untried(self) -> &'static [&'static str] {
        match self {
            LightId::Keyboard => &["wheel", "starlight", "painted"],
            LightId::Mousemat => &[],
            LightId::Board => &["breathing", "wave", "spectrum"],
            LightId::Ram => &["wave", "spectrum"],
        }
    }

    /// The board breathes in one colour, never two or random ones.
    pub fn only_one_colour(self) -> bool {
        self == LightId::Board
    }

    /// The board and the memory have no way to dim their own wave and spectrum.
    pub fn dims(self, effect: &Effect) -> bool {
        !matches!(self, LightId::Board | LightId::Ram) || !matches!(effect, Effect::Wave(..) | Effect::Spectrum)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Colour(pub u8, pub u8, pub u8);

impl Colour {
    pub fn parse(text: &str) -> Result<Colour> {
        match unhex(text.strip_prefix('#').unwrap_or(text)).as_deref() {
            Some(&[r, g, b]) => Ok(Colour(r, g, b)),
            _ => Err(Error::Invalid(format!("\"{text}\" isn't a colour; use RRGGBB, like 00DCFF"))),
        }
    }
}

/// Where each hue's name ends, going round from red.
const HUES: [(f32, &str); 12] = [
    (12.0, "Red"),
    (38.0, "Orange"),
    (52.0, "Amber"),
    (66.0, "Yellow"),
    (95.0, "Lime"),
    (150.0, "Green"),
    (172.0, "Mint"),
    (200.0, "Cyan"),
    (250.0, "Blue"),
    (285.0, "Violet"),
    (345.0, "Pink"),
    (361.0, "Red"),
];

impl Colour {
    /// What a person would call it.
    pub fn label(self) -> String {
        let [r, g, b] = [self.0, self.1, self.2].map(f32::from);
        let (most, least) = (r.max(g).max(b), r.min(g).min(b));
        if self == Colour(0xFF, 0xD9, 0xA8) {
            return "Warm white".into();
        }
        if most == 0.0 {
            return "Black".into();
        }
        let (spread, strength) = (most - least, (most - least) / most);
        if strength < 0.1 {
            return "White".into();
        }
        let sixth = if most == r {
            ((g - b) / spread).rem_euclid(6.0)
        } else if most == g {
            (b - r) / spread + 2.0
        } else {
            (r - g) / spread + 4.0
        };
        let name = HUES.iter().find(|(end, _)| sixth * 60.0 < *end).map_or("Red", |(_, n)| n);
        if strength < 0.4 { format!("Pale {}", name.to_lowercase()) } else { name.into() }
    }
}

impl fmt::Display for Colour {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }
}

impl TryFrom<String> for Colour {
    type Error = Error;
    fn try_from(s: String) -> Result<Colour> {
        Colour::parse(&s)
    }
}

impl From<Colour> for String {
    fn from(c: Colour) -> String {
        c.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Speed {
    Slow,
    #[default]
    Normal,
    Fast,
}

impl Speed {
    pub const ALL: [Speed; 3] = [Speed::Slow, Speed::Normal, Speed::Fast];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Off,
    Solid(Colour),
    /// No colours means the device picks its own.
    Breathing(Vec<Colour>),
    Wave(Direction, Speed),
    /// A wave that turns around the middle of the keyboard.
    Wheel(Direction, Speed),
    Spectrum,
    /// Keys light at random and fade. No colours means the device picks its own.
    Starlight(Vec<Colour>, Speed),
    /// Keys light when pressed and fade; time runs from 1 (short) to 4 (long).
    Reactive { colour: Colour, time: u8 },
    /// Every key in its own colour.
    Painted(Painting),
}

impl Effect {
    pub fn name(&self) -> &'static str {
        match self {
            Effect::Off => "off",
            Effect::Solid(_) => "solid",
            Effect::Breathing(_) => "breathing",
            Effect::Wave(..) => "wave",
            Effect::Wheel(..) => "wheel",
            Effect::Starlight(..) => "starlight",
            Effect::Spectrum => "spectrum",
            Effect::Reactive { .. } => "reactive",
            Effect::Painted(_) => "painted",
        }
    }
}

/// One device's lighting. This is also its shape in the settings file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "LightJson", into = "LightJson")]
pub struct Light {
    pub effect: Effect,
    /// Percent. None leaves the brightness alone.
    pub brightness: Option<u8>,
}

impl Light {
    pub fn solid(colour: Colour) -> Light {
        Light { effect: Effect::Solid(colour), brightness: None }
    }
}

impl fmt::Display for Light {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.effect.name())?;
        match &self.effect {
            Effect::Solid(c) => write!(f, " {c}")?,
            Effect::Breathing(cs) | Effect::Starlight(cs, _) => cs.iter().try_for_each(|c| write!(f, " {c}"))?,
            Effect::Wave(d, _) | Effect::Wheel(d, _) => write!(f, " {}", if *d == Direction::Left { "left" } else { "right" })?,
            Effect::Reactive { colour, time } => write!(f, " {colour} time {time}")?,
            Effect::Painted(p) => write!(f, " in {} colours", p.count())?,
            Effect::Off | Effect::Spectrum => {}
        }
        if let Effect::Wave(_, s) | Effect::Wheel(_, s) | Effect::Starlight(_, s) = &self.effect
            && *s != Speed::Normal
        {
            f.write_str(if *s == Speed::Slow { ", slow" } else { ", fast" })?;
        }
        match self.brightness {
            Some(b) => write!(f, ", brightness {b}%"),
            None => Ok(()),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LightJson {
    effect: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    colours: Vec<Colour>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    direction: Option<Direction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    time: Option<u8>,
    /// Left out when it's normal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    speed: Option<Speed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    brightness: Option<u8>,
    /// Only for painted: the keys that aren't in the one colour above, by theirs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    keys: BTreeMap<Colour, Vec<String>>,
}

/// Build an effect from loose parts (the command line or the settings file), saying what's missing.
pub fn build_effect(
    name: &str,
    colours: &[Colour],
    direction: Option<Direction>,
    time: Option<u8>,
    speed: Option<Speed>,
) -> Result<Effect> {
    let count = |allowed: &[usize], need: &str| {
        if allowed.contains(&colours.len()) { Ok(()) } else { Err(Error::Invalid(format!("{name} takes {need}"))) }
    };
    if direction.is_some() && !matches!(name, "wave" | "wheel") {
        return Err(Error::Invalid(format!("{name} has no direction")));
    }
    if speed.is_some() && !matches!(name, "wave" | "wheel" | "starlight") {
        return Err(Error::Invalid(format!("{name} has no speed")));
    }
    let speed = speed.unwrap_or_default();
    if time.is_some() && name != "reactive" {
        return Err(Error::Invalid(format!("{name} has no time")));
    }
    Ok(match name {
        "off" => {
            count(&[0], "no colour")?;
            Effect::Off
        }
        "solid" => {
            count(&[1], "one colour")?;
            Effect::Solid(colours[0])
        }
        "breathing" => {
            count(&[0, 1, 2], "up to two colours")?;
            Effect::Breathing(colours.to_vec())
        }
        "wave" => {
            count(&[0], "no colour")?;
            Effect::Wave(direction.unwrap_or(Direction::Right), speed)
        }
        "wheel" => {
            count(&[0], "no colour")?;
            Effect::Wheel(direction.unwrap_or(Direction::Right), speed)
        }
        "starlight" => {
            count(&[0, 1, 2], "up to two colours")?;
            Effect::Starlight(colours.to_vec(), speed)
        }
        "spectrum" => {
            count(&[0], "no colour")?;
            Effect::Spectrum
        }
        "reactive" => {
            count(&[1], "one colour")?;
            let time = time.unwrap_or(2);
            if !(1..=4).contains(&time) {
                return Err(Error::Invalid("reactive time runs from 1 to 4".into()));
            }
            Effect::Reactive { colour: colours[0], time }
        }
        _ => {
            let all = LightId::Keyboard.effects().iter().filter(|e| **e != "painted").copied().collect::<Vec<_>>().join(", ");
            return Err(Error::Invalid(format!("no effect called \"{name}\"; there's {all}")));
        }
    })
}

pub fn check_percent(b: u8) -> Result<u8> {
    if b <= 100 { Ok(b) } else { Err(Error::Invalid("brightness runs from 0 to 100".into())) }
}

impl TryFrom<LightJson> for Light {
    type Error = Error;
    fn try_from(j: LightJson) -> Result<Light> {
        let effect = match j.effect.as_str() {
            "painted" => Effect::Painted(Painting::from_names(j.colours.first().copied().unwrap_or(Colour(0, 0, 0)), &j.keys)?),
            name => build_effect(name, &j.colours, j.direction, j.time, j.speed)?,
        };
        Ok(Light {
            effect,
            brightness: j.brightness.map(check_percent).transpose()?,
        })
    }
}

impl From<Light> for LightJson {
    fn from(l: Light) -> LightJson {
        let effect = l.effect.name().to_string();
        let speed = match &l.effect {
            Effect::Wave(_, s) | Effect::Wheel(_, s) | Effect::Starlight(_, s) => Some(*s).filter(|s| *s != Speed::Normal),
            _ => None,
        };
        let (most, keys) = if let Effect::Painted(p) = &l.effect { p.names() } else { Default::default() };
        let (colours, direction, time) = match l.effect {
            Effect::Solid(c) => (vec![c], None, None),
            Effect::Breathing(cs) | Effect::Starlight(cs, _) => (cs, None, None),
            Effect::Wave(d, _) | Effect::Wheel(d, _) => (vec![], Some(d), None),
            Effect::Reactive { colour, time } => (vec![colour], None, Some(time)),
            Effect::Painted(_) => (vec![most], None, None),
            Effect::Off | Effect::Spectrum => (vec![], None, None),
        };
        LightJson { effect, colours, direction, time, speed, brightness: l.brightness, keys }
    }
}

/// His looks, in the order he sees them. In the settings file they're one object, by name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Looks(Vec<(String, Look)>);

impl Looks {
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Look)> {
        self.0.iter().map(|(n, l)| (n, l))
    }

    fn place(&self, name: &str) -> Option<usize> {
        self.0.iter().position(|(n, _)| n == name)
    }

    pub fn get(&self, name: &str) -> Option<&Look> {
        self.place(name).map(|i| &self.0[i].1)
    }

    /// A new one goes first. One that's there already is changed where it is.
    pub fn put(&mut self, name: &str, look: Look) {
        match self.place(name) {
            Some(i) => self.0[i].1 = look,
            None => self.0.insert(0, (name.into(), look)),
        }
    }

    pub fn copy(&mut self, name: &str, new: &str) {
        if let Some(i) = self.place(name) {
            self.0.insert(i + 1, (new.into(), self.0[i].1.clone()));
        }
    }

    pub fn rename(&mut self, old: &str, new: &str) {
        if let Some(i) = self.place(old) {
            self.0[i].0 = new.into();
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.0.retain(|(n, _)| n != name);
    }

    /// This name, or with the first number after it that nothing else has.
    pub fn free_name(&self, name: &str) -> String {
        let names = std::iter::once(name.to_string()).chain((2..).map(|n| format!("{name} {n}")));
        names.into_iter().find(|n| self.get(n).is_none()).expect("numbers don't run out")
    }
}

impl Serialize for Looks {
    fn serialize<S: serde::Serializer>(&self, to: S) -> std::result::Result<S::Ok, S::Error> {
        to.collect_map(self.iter())
    }
}

impl<'de> Deserialize<'de> for Looks {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> std::result::Result<Looks, D::Error> {
        struct InOrder;
        impl<'de> serde::de::Visitor<'de> for InOrder {
            type Value = Looks;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("looks by name")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> std::result::Result<Looks, A::Error> {
                let mut looks = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    looks.push(entry);
                }
                Ok(Looks(looks))
            }
        }
        from.deserialize_map(InOrder)
    }
}

/// A look in a file of its own, for another PC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LookFile {
    pub name: String,
    pub look: Look,
}

/// A named look: what each light does. A missing device is left alone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Look {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard: Option<Light>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mousemat: Option<Light>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<Light>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ram: Option<Light>,
}

impl Look {
    pub fn all(light: Light) -> Look {
        Look { keyboard: Some(light.clone()), mousemat: Some(light.clone()), board: Some(light.clone()), ram: Some(light) }
    }

    pub fn is_empty(&self) -> bool {
        *self == Look::default()
    }

    pub fn get(&self, id: LightId) -> Option<&Light> {
        match id {
            LightId::Keyboard => self.keyboard.as_ref(),
            LightId::Mousemat => self.mousemat.as_ref(),
            LightId::Board => self.board.as_ref(),
            LightId::Ram => self.ram.as_ref(),
        }
    }

    pub fn set(&mut self, id: LightId, light: Option<Light>) {
        match id {
            LightId::Keyboard => self.keyboard = light,
            LightId::Mousemat => self.mousemat = light,
            LightId::Board => self.board = light,
            LightId::Ram => self.ram = light,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_colours_the_way_a_person_would() {
        let named = [("00DCFF", "Cyan"), ("7B3DFF", "Violet"), ("FF2FB3", "Pink"), ("1FE05A", "Green"), ("B3FF46", "Lime"), ("FF7A1A", "Orange")];
        for (hex, name) in named.into_iter().chain([("FF2A2A", "Red"), ("FFFFFF", "White"), ("FFD9A8", "Warm white"), ("8080FF", "Blue"), ("C0C0FF", "Pale blue")]) {
            assert_eq!(Colour::parse(hex).unwrap().label(), name, "{hex}");
        }
    }

    #[test]
    fn looks_keep_their_order_in_the_file() {
        let mut looks = Looks::default();
        let look = |r| Look::all(Light::solid(Colour(r, 0, 0)));
        for (i, name) in ["Zed", "Alpha", "Mid"].into_iter().enumerate() {
            looks.put(name, look(i as u8));
        }
        looks.copy("Alpha", &looks.free_name("Alpha copy"));
        looks.rename("Zed", "Last");
        let back: Looks = serde_json::from_str(&serde_json::to_string(&looks).unwrap()).unwrap();
        assert_eq!(back, looks);
        assert_eq!(back.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Mid", "Alpha", "Alpha copy", "Last"]);
        assert_eq!(back.free_name("Mid"), "Mid 2");
    }
}
