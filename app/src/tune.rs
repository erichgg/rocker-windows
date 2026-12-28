//! Making lamps match the colour that was picked. The settings keep the picked colour; only the bytes
//! sent to a device go through here.
//!
//! A screen spends most of its range on dark shades, and a lamp doesn't: 40 on a screen is about 5% of
//! full light, but a lamp told 40 gives 25%. So a mixed colour comes out pale. Depth undoes that.

use serde::{Deserialize, Serialize};

use crate::look::{Colour, Effect};

/// All zero sends the picked colour as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Tune {
    /// 0 to 100. 67 is the curve screens use.
    pub depth: u8,
    /// -50 (cooler) to 50 (warmer).
    pub warmth: i8,
    /// -50 (greener) to 50 (pinker).
    pub tint: i8,
}

impl Tune {
    pub fn is_neutral(&self) -> bool {
        *self == Tune::default()
    }

    pub fn colour(&self, c: Colour) -> Colour {
        let picked = [c.0, c.1, c.2];
        let max = picked.into_iter().max().unwrap_or(0);
        if self.is_neutral() || max == 0 {
            return c;
        }
        let gamma = 1.0 + self.depth.min(100) as f32 / 100.0 * 1.8;
        let mut v = picked.map(|p| (p as f32 / 255.0).powf(gamma));
        let (warmth, tint) = (self.warmth.clamp(-50, 50) as f32 / 100.0, self.tint.clamp(-50, 50) as f32 / 100.0);
        // Only ever turn a channel down, so nothing clips.
        let keep = [
            (1.0 + warmth.min(0.0)) * (1.0 + tint.min(0.0)),
            1.0 - tint.max(0.0),
            (1.0 - warmth.max(0.0)) * (1.0 + tint.min(0.0)),
        ];
        // Balance is about how channels mix. A colour with one channel has nothing to balance, so pure
        // red, green, and blue keep their full light.
        let mut sorted = v;
        sorted.sort_by(f32::total_cmp);
        let mix = sorted[1] / sorted[2];
        v.iter_mut().zip(keep).for_each(|(v, k)| *v *= 1.0 - (1.0 - k) * mix);
        let byte = |i: usize| match (v[i] * 255.0).round() as u8 {
            // A dim colour mustn't turn into off.
            0 if picked[i] == max => 1,
            b => b,
        };
        Colour(byte(0), byte(1), byte(2))
    }

    pub fn effect(&self, e: &Effect) -> Effect {
        match e {
            Effect::Solid(c) => Effect::Solid(self.colour(*c)),
            Effect::Breathing(cs) => Effect::Breathing(cs.iter().map(|c| self.colour(*c)).collect()),
            Effect::Starlight(cs, s) => Effect::Starlight(cs.iter().map(|c| self.colour(*c)).collect(), *s),
            Effect::Reactive { colour, time } => Effect::Reactive { colour: self.colour(*colour), time: *time },
            Effect::Painted(p) => Effect::Painted(p.map(|c| self.colour(c))),
            other => other.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXTREMES: [Tune; 5] = [
        Tune { depth: 67, warmth: 0, tint: 0 },
        Tune { depth: 100, warmth: 50, tint: 50 },
        Tune { depth: 100, warmth: -50, tint: -50 },
        Tune { depth: 0, warmth: 50, tint: -50 },
        Tune { depth: 0, warmth: -50, tint: 50 },
    ];

    #[test]
    fn neutral_changes_nothing() {
        for c in [Colour(0, 0xDC, 0xFF), Colour(1, 2, 3), Colour(255, 255, 255), Colour(0, 0, 0)] {
            assert_eq!(Tune::default().colour(c), c);
        }
    }

    #[test]
    fn pure_colours_are_untouched_and_cyan_never_gains_red() {
        for t in EXTREMES {
            for c in [Colour(255, 0, 0), Colour(0, 255, 0), Colour(0, 0, 255)] {
                assert_eq!(t.colour(c), c, "{t:?}");
            }
            let cyan = t.colour(Colour(0, 0xDC, 0xFF));
            assert!(cyan.0 == 0 && cyan.1 > 60 && cyan.2 > 60, "{t:?} gives {cyan}");
        }
    }

    #[test]
    fn depth_takes_the_pale_out_and_never_turns_a_light_off() {
        let t = EXTREMES[0];
        assert_eq!(t.colour(Colour(0xC5, 0x40, 0x40)), Colour(0x90, 0x0C, 0x0C));
        assert_ne!(t.colour(Colour(3, 3, 3)), Colour(0, 0, 0));
        assert_eq!(t.colour(Colour(255, 255, 255)), Colour(255, 255, 255));
    }

    #[test]
    fn warmer_white_has_less_blue_and_pinker_has_less_green() {
        let white = Colour(255, 255, 255);
        assert_eq!(Tune { warmth: 20, ..Tune::default() }.colour(white), Colour(255, 255, 204));
        assert_eq!(Tune { tint: 20, ..Tune::default() }.colour(white), Colour(255, 204, 255));
    }
}
