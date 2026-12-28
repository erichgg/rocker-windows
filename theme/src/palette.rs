//! Every colour from two: the background and the accent. The rules are in design/brand2/palette.md, and this is
//! design/brand2/src/palette.mjs line for line. A test compares the two.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl std::fmt::Debug for Rgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self}")
    }
}

impl std::fmt::Display for Rgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }
}

impl std::str::FromStr for Rgb {
    type Err = String;

    /// "#1B1A1D", with or without the #, or the short "#FA3".
    fn from_str(text: &str) -> Result<Rgb, String> {
        let hex = text.trim().trim_start_matches('#');
        let long: String = if hex.len() == 3 { hex.chars().flat_map(|c| [c, c]).collect() } else { hex.into() };
        match u32::from_str_radix(&long, 16) {
            Ok(n) if long.len() == 6 && long.chars().all(|c| c.is_ascii_hexdigit()) => Ok(Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)),
            _ => Err(format!("{text} isn't a colour code like #1B1A1D")),
        }
    }
}

impl Serialize for Rgb {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Rgb, D::Error> {
        String::deserialize(d)?.parse().map_err(serde::de::Error::custom)
    }
}

const fn hex(n: u32) -> Rgb {
    Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

const WHITE: Rgb = hex(0xFFFFFF);
const BLACK: Rgb = hex(0x000000);

/// Lightness, strength, and hue in degrees, in OKLCH.
type Lch = [f64; 3];

fn parts(c: Rgb) -> [f64; 3] {
    [c.0, c.1, c.2].map(|v| v as f64 / 255.0)
}

fn solid(c: [f64; 3]) -> Rgb {
    let [r, g, b] = c.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5).floor() as u8);
    Rgb(r, g, b)
}

fn linear(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn gamma(v: f64) -> f64 {
    if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn brightness(c: Rgb) -> f64 {
    let [r, g, b] = parts(c).map(linear);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// How far apart two colours are to read, from 1 to 21. Text needs 4.5.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (x, y) = (brightness(a), brightness(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

fn lch(c: Rgb) -> Lch {
    let [r, g, b] = parts(c).map(linear);
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
    let b = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
    [0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s, a.hypot(b), (b.atan2(a).to_degrees() + 360.0) % 360.0]
}

fn raw([l, c, h]: Lch) -> [f64; 3] {
    let (a, b) = (c * h.to_radians().cos(), c * h.to_radians().sin());
    let x = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let y = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let z = (l - 0.0894841775 * a - 1.291485548 * b).powi(3);
    [
        4.0767416621 * x - 3.3077115913 * y + 0.2309699292 * z,
        -1.2684380046 * x + 2.6097574011 * y - 0.3413193965 * z,
        -0.0041960863 * x - 0.7034186147 * y + 1.707614701 * z,
    ]
}

/// The same lightness and hue, with only as much colour as a screen can show.
fn from([l, mut c, h]: Lch) -> Rgb {
    let l = l.clamp(0.0, 1.0);
    let fits = |c: f64| raw([l, c, h]).iter().all(|v| (-1e-4..=1.0001).contains(v));
    if !fits(c) {
        let (mut low, mut high) = (0.0, c);
        for _ in 0..20 {
            let middle = (low + high) / 2.0;
            if fits(middle) { low = middle } else { high = middle }
        }
        c = low;
    }
    solid(raw([l, c, h]).map(|v| gamma(v.max(0.0))))
}

/// The nearest lightness that can be read on all of these, going lighter on dark and darker on light.
fn reach(colour: Rgb, on: &[Rgb], want: f64, up: bool) -> Rgb {
    let [l, c, h] = lch(colour);
    let reads = |x: Rgb| on.iter().all(|s| contrast(x, *s) >= want);
    if reads(from([l, c, h])) {
        return colour;
    }
    let mut at = l;
    while (0.0..=1.0).contains(&at) {
        let x = from([at, c, h]);
        if reads(x) {
            return x;
        }
        at += if up { 0.004 } else { -0.004 };
    }
    if up { WHITE } else { BLACK }
}

macro_rules! roles {
    ($($name:ident: $what:literal,)*) => {
        /// Every colour a window uses, by what it's for.
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Palette {
            pub dark: bool,
            $(#[doc = $what] pub $name: Rgb,)*
        }

        impl Palette {
            pub fn all(&self) -> Vec<(&'static str, Rgb)> {
                vec![$((stringify!($name), self.$name),)*]
            }
        }
    };
}

roles! {
    panel: "The window.",
    strip: "Bars along the top of something.",
    mat: "Behind a graph or a picture.",
    title: "The title bar.",
    row_hover: "A row under the pointer.",
    rule: "A thin line between rows.",
    ctl: "A button.",
    ctl_hover: "A button under the pointer.",
    line: "A border.",
    track: "What a slider runs on.",
    ink: "Text.",
    soft: "Second text.",
    faint: "Text that's only there if he looks for it.",
    off: "A switch that's off.",
    on_ink: "Text on a chosen button, which is filled with ink.",
    hot: "The accent.",
    on_hot: "Text on the accent.",
    hot_hover: "The accent under the pointer.",
    hot_text: "The accent as text, ticks, and thin lines.",
    edge: "Round the accent.",
    good: "Something is fine.",
    bad: "Something isn't.",
    blue: "Apps in a graph.",
    green: "Apps in a graph.",
    teal: "Apps in a graph.",
    violet: "Apps in a graph.",
    pink: "Apps in a graph.",
    held: "Shared memory in a graph.",
    win: "Windows in a graph.",
    light: "The keyboard and mousemat, when they follow the accent.",
}

/// Where each colour is in [`Palette::graph`]. Before these are the nine for apps.
pub mod graph {
    pub const APPS: usize = 9;
    pub const WINDOWS: usize = 9;
    /// Shared memory, and the rest of a drive.
    pub const SHARED: usize = 10;
    /// Everything too small to have a colour.
    pub const SMALLER: usize = 11;
    /// What a scan of the drive couldn't explain.
    pub const MISSING: usize = 12;
}

impl Palette {
    /// The colours in a graph. An app keeps its hue in every theme.
    pub fn graph(&self) -> [Rgb; 13] {
        let shown = |n| reach(hex(n), &[self.mat], 3.0, self.dark);
        [
            self.blue,
            self.green,
            self.violet,
            self.pink,
            self.teal,
            shown(0xB08D3C),
            shown(0x7EA047),
            shown(0xB56FC4),
            shown(0x5C72C9),
            self.win,
            self.held,
            self.track,
            shown(0x8E6B3E),
        ]
    }
}

pub fn palette(background: Rgb, accent: Rgb, dark: bool) -> Palette {
    let [l0, c0, h] = lch(background);
    let [al, ac, ah] = lch(accent);
    // The window. In the mode it was picked for, it's the exact colour he chose, unless it's too bright or too dark for text.
    let l = if dark { l0.clamp(0.15, 0.30) } else if l0 > 0.9 { l0.clamp(0.93, 0.985) } else { 0.965 };
    let c = if dark { c0.min(0.07) } else { (c0 * 0.3).min(0.011) };
    let panel = if l == l0 && c == c0 { background } else { from([l, c, h]) };
    let base = lch(panel)[0];
    let step = |on_dark: f64, on_light: f64| from([base + if dark { on_dark } else { on_light }, c, h]);
    let (strip, mat, title) = (step(-0.038, -0.050), step(-0.027, -0.022), step(0.024, -0.034));
    let (row_hover, rule, ctl) = (step(0.032, -0.022), step(0.077, -0.075), step(0.066, -0.062));
    let ctl_hover = step(0.120, -0.100);
    let (all, quiet) = ([panel, strip, mat, title, ctl, ctl_hover], [panel, strip, mat, row_hover, ctl]);
    let tint = c0.min(0.012);
    let pick = |on_dark: f64, on_light: f64| if dark { on_dark } else { on_light };

    let ink = reach(from([pick(0.957, 0.235), pick(0.0045, tint), if dark { ah } else { h }]), &all, 7.0, dark);
    // The accent. The fill is always exactly what he picked.
    let (deep, pale) = (from([0.21, ac.min(0.05), ah]), from([0.985, ac.min(0.01), ah]));
    let mut on_hot = if contrast(deep, accent) >= contrast(pale, accent) { deep } else { pale };
    if contrast(on_hot, accent) < 4.5 {
        on_hot = if contrast(BLACK, accent) > contrast(WHITE, accent) { BLACK } else { WHITE };
    }
    let hot_text = reach(accent, &[panel, strip, mat, ctl], 4.5, dark);
    // Apps in a graph keep the same hues in every theme, moved only until they show on this background.
    let app = |n| reach(hex(n), &[mat], 3.0, dark);
    // The lights shine, so a dark colour goes to full brightness at the same hue.
    let most = parts(accent).into_iter().fold(0.0, f64::max);
    Palette {
        dark,
        panel,
        strip,
        mat,
        title,
        row_hover,
        rule,
        ctl,
        ctl_hover,
        line: step(0.165, -0.165),
        track: step(0.210, -0.235),
        ink,
        soft: reach(from([pick(0.752, 0.47), tint * 1.3, h]), &all, 4.5, dark),
        faint: reach(from([pick(0.60, 0.56), tint * 1.3, h]), &quiet, 4.5, dark),
        off: reach(from([base, tint * 1.3, h]), &[panel, ctl], 3.0, dark),
        on_ink: if contrast(panel, ink) >= 4.5 { panel } else if dark { BLACK } else { WHITE },
        hot: accent,
        on_hot,
        hot_hover: from([al + if brightness(on_hot) < 0.2 { 0.045 } else { -0.045 }, ac, ah]),
        hot_text,
        // An outline only when the fill alone is hard to see.
        edge: if contrast(accent, panel) >= 3.0 && contrast(accent, ctl) >= 3.0 { accent } else { hot_text },
        good: reach(from([pick(0.79, 0.52), 0.15, 150.0]), &quiet, 4.5, dark),
        bad: reach(from([pick(0.74, 0.54), 0.17, 33.0]), &quiet, 4.5, dark),
        blue: app(0x3987E5),
        green: app(0x199E70),
        teal: app(0x2B9DB5),
        violet: app(0x9085E9),
        pink: app(0xD55181),
        held: step(0.155, -0.24),
        win: step(0.33, -0.42),
        light: if most > 0.0 { solid(parts(accent).map(|v| v / most)) } else { WHITE },
    }
}

/// The body of a mark in a theme he made: nearly white, with a trace of the accent.
pub(crate) fn body(accent: Rgb) -> Rgb {
    let [_, c, h] = lch(accent);
    from([0.955, c.min(0.013), h])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made by `node theme/make-expected.mjs`, from the mockup's own rules.
    const EXPECTED: &str = include_str!("../expected.txt");

    fn at(text: &str) -> Rgb {
        text.parse().unwrap()
    }

    #[test]
    fn the_same_colours_as_the_mockup() {
        let mut lines = 0;
        for line in EXPECTED.lines() {
            let mut words = line.split(' ');
            let (background, accent, mode) = (words.next().unwrap(), words.next().unwrap(), words.next().unwrap());
            let mine = palette(at(background), at(accent), mode == "dark").all();
            let theirs: Vec<(String, Rgb)> = words.map(|w| w.split_once('=').unwrap()).map(|(k, v)| (k.into(), at(v))).collect();
            assert_eq!(mine.len(), theirs.len());
            for (name, want) in theirs {
                let got = mine.iter().find(|m| m.0 == name).unwrap_or_else(|| panic!("no {name}")).1;
                assert_eq!(got, want, "{name} for {background} and {accent} in {mode}");
            }
            lines += 1;
        }
        assert!(lines >= 40, "{lines}");
    }

    #[test]
    fn everything_can_be_read_whatever_he_picks() {
        // Every hue, from nearly black to nearly white, as the background and as the accent.
        let some: Vec<Rgb> = (0..12).flat_map(|h| [0.1, 0.3, 0.55, 0.8, 0.97].map(|l| from([l, 0.2, h as f64 * 30.0]))).chain([BLACK, WHITE, at("#808080")]).collect();
        for b in &some {
            for a in &some {
                for dark in [true, false] {
                    let p = palette(*b, *a, dark);
                    let reads = |x: Rgb, on: Rgb, want: f64, what: &str| assert!(contrast(x, on) >= want, "{what} for {b} and {a}, dark {dark}: {x} on {on} is {:.2}", contrast(x, on));
                    for on in [p.panel, p.strip, p.mat, p.title, p.ctl, p.ctl_hover] {
                        reads(p.ink, on, 7.0, "text");
                        reads(p.soft, on, 4.5, "second text");
                    }
                    for on in [p.panel, p.strip, p.mat, p.row_hover, p.ctl] {
                        [(p.faint, "faint"), (p.good, "good"), (p.bad, "bad")].into_iter().for_each(|(x, what)| reads(x, on, 4.5, what));
                    }
                    [p.panel, p.strip, p.mat, p.ctl].into_iter().for_each(|on| reads(p.hot_text, on, 4.5, "the accent as text"));
                    reads(p.on_hot, p.hot, 4.5, "text on the accent");
                    reads(p.on_ink, p.ink, 4.5, "text on a chosen button");
                    for on in [p.panel, p.ctl] {
                        reads(p.off, on, 3.0, "a switch that's off");
                        reads(p.edge, on, 3.0, "the accent's edge");
                    }
                }
            }
        }
    }

    #[test]
    fn a_colour_is_typed_the_ways_people_type_them() {
        assert_eq!(at("#1b1a1d"), Rgb(0x1B, 0x1A, 0x1D));
        assert_eq!((at(" 1B1A1D "), at("#fa3")), (Rgb(0x1B, 0x1A, 0x1D), Rgb(0xFF, 0xAA, 0x33)));
        assert!(["", "#", "#12", "#12345", "#12345G", "+12345", "blue"].iter().all(|t| t.parse::<Rgb>().is_err()));
    }
}
