//! The drawing's dark colours.

pub fn rgb(v: u32) -> [u8; 3] { [(v >> 16) as u8, (v >> 8) as u8, v as u8] }

/// oklch to screen colours, as the drawing's page does it.
pub fn lch(l: f32, c: f32, h: f32) -> [u8; 3] {
    let (a, b) = (c * h.to_radians().cos(), c * h.to_radians().sin());
    let [l_, m, s] = [l + 0.396_337_78 * a + 0.215_803_76 * b, l - 0.105_561_346 * a - 0.063_854_17 * b, l - 0.089_484_18 * a - 1.291_485_5 * b].map(|v| v * v * v);
    [4.076_741_7 * l_ - 3.307_711_6 * m + 0.230_969_94 * s, -1.268_438 * l_ + 2.609_757_4 * m - 0.341_319_38 * s, -0.004_196_086_3 * l_ - 0.703_418_6 * m + 1.707_614_7 * s]
        .map(|v| { let v = v.clamp(0., 1.); ((if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1. / 2.4) - 0.055 }) * 255.).round() as u8 })
}

// T3 dark theme. The chromatic entries are its OKLCH values converted to sRGB.
// Slint and the GPU share these values, including the thumbnail and overview palettes.
pub const BG: u32 = 0x000000;
pub const FG: u32 = 0xf5f5f5;
pub const SOFT: u32 = 0xa1a1a1;
pub const FAINT: u32 = 0x888888;
pub const ROW: u32 = 0x1e1e1e;
pub const PAPER: u32 = 0x111111;
pub const WORK: u32 = 0x51a2ff;
pub const WAIT: u32 = 0xffb900;
pub const ASKED: u32 = 0xb08a4e;
pub const FAIL: u32 = 0xff6467;
const PRIMARY: u32 = 0x346bf1;
const GOOD: u32 = 0x00d492;
const WHITE: u32 = 0xffffff;
const BORDER: u8 = 20; // 8% white
pub const LINE: Ink = Ink(WHITE | (BORDER as u32) << 24);

/// Dark stays T3 black. The second palette follows the approved page's light variables.
pub fn colour(light: bool, v: u32) -> u32 {
    if !light { return v }
    match v {
        BG | PAPER => 0xffffff,
        FG => 0x18181b,
        SOFT => 0x61616b,
        FAINT => 0x696972,
        ROW => 0xe7e7ea,
        WORK | PRIMARY => 0x1965c7,
        WAIT => 0xa05402,
        ASKED => 0x815115,
        FAIL => 0xc13136,
        GOOD => 0x15743e,
        _ => v,
    }
}

pub fn edge(light: bool) -> Ink { if light { Ink::new(rgb(0xe4e4e7)) } else { LINE } }

impl Hue {
    pub fn themed(h: f32, light: bool) -> Hue {
        if !light { return Self::new(h) }
        let c = |l, chroma| Ink::new(lch(l, chroma, h));
        Hue { card: c(0.925, 0.05), edge: c(0.76, 0.05), ink: c(0.3, 0.05), sub: c(0.425, 0.045),
            wire: c(0.66, 0.08), area: c(0.972, 0.012), logo: c(0.82, 0.07) }
    }
}

pub fn apply(ui: &crate::Main, light: bool) {
    use slint::{Color, ComponentHandle};
    let look = ui.global::<crate::Look>();
    ui.set_light(light);
    // The Library is made when it's first opened, and it only hears about a change after that.
    ui.global::<crate::Books>().set_light(light);
    ui.global::<crate::Road>().set_light(light);
    let solid = |v| Color::from_argb_encoded(0xff000000 | colour(light, v));
    let white = |a: u8| Color::from_argb_encoded((a as u32) << 24 | WHITE);
    look.set_bg(solid(BG));
    look.set_paper(solid(PAPER));
    look.set_chosen(solid(ROW));
    look.set_text(solid(FG));
    look.set_soft(solid(SOFT));
    look.set_faint(solid(FAINT));
    look.set_wait(solid(WAIT));
    look.set_bad(solid(FAIL));
    look.set_good(solid(GOOD));
    look.set_work(solid(WORK));
    look.set_primary(solid(PRIMARY));
    look.set_line(if light { solid(0xe4e4e7) } else { white(BORDER) });
    look.set_input_line(if light { solid(0xd5d5da) } else { white(28) });
    look.set_hover(if light { solid(0xf0f0f2) } else { white(10) });
}

/// A colour the graphics card reads: red lowest, see-through highest.
#[derive(Clone, Copy)]
pub struct Ink(pub u32);
impl Ink {
    pub fn new(c: [u8; 3]) -> Ink { Ink(u32::from_le_bytes([c[0], c[1], c[2], 255])) }
    pub fn fade(self, a: f32) -> u32 { (self.0 & 0xff_ffff) | (((self.0 >> 24) as f32 * a.clamp(0., 1.)).round() as u32) << 24 }
}

#[derive(Clone, Copy)]
pub struct Hue { pub card: Ink, pub edge: Ink, pub ink: Ink, pub sub: Ink, pub wire: Ink, pub area: Ink, pub logo: Ink }
impl Hue {
    pub fn new(h: f32) -> Hue {
        let c = |l, c| Ink::new(lch(l, c, h));
        Hue { card: c(0.287, 0.031), edge: c(0.41, 0.048), ink: c(0.95, 0.025), sub: c(0.8, 0.035), wire: c(0.5, 0.065), area: c(0.225, 0.028), logo: c(0.55, 0.12) }
    }
}

/// How different two colors look: 0 is the same.
#[cfg(test)]
pub fn apart(a: u32, b: u32) -> f32 {
    let lab = |v: u32| {
        let [r, g, b] = rgb(v).map(|v| { let v = v as f32 / 255.; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } });
        let l = (0.41222147 * r + 0.53633254 * g + 0.05144599 * b).cbrt();
        let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
        let s = (0.08830246 * r + 0.28171884 * g + 0.6299787 * b).cbrt();
        [0.21045426 * l + 0.7936178 * m - 0.004072047 * s, 1.9779985 * l - 2.4285922 * m + 0.4505937 * s, 0.025904037 * l + 0.78277177 * m - 0.80867577 * s]
    };
    let (a, b) = (lab(a), lab(b));
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light(c: Ink) -> f32 {
        let [r, g, b, _] = c.0.to_le_bytes().map(|v| {
            let v = v as f32 / 255.;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    #[test]
    fn every_project_tint_has_readable_text() {
        let mut worst = 21f32;
        for h in 0..360 {
            let hue = Hue::new(h as f32);
            for ink in [hue.ink, hue.sub] {
                for bg in [hue.card, hue.area, Ink::new(rgb(BG))] {
                    worst = worst.min((light(ink) + 0.05) / (light(bg) + 0.05));
                }
            }
        }
        eprintln!("Minimum project contrast {worst:.2} to 1");
        assert!(worst >= 4.5);
    }

    #[test]
    fn light_mode_keeps_the_approved_paper_and_contrast() {
        assert_eq!(colour(true, BG), 0xffffff);
        for h in 0..360 {
            let hue = Hue::themed(h as f32, true);
            for text in [hue.ink, hue.sub] {
                for surface in [hue.area, hue.card] {
                    assert!((light(surface) + 0.05) / (light(text) + 0.05) >= 4.5)
                }
            }
        }
        for ink in [FG, SOFT, FAINT, WAIT, WORK, FAIL] {
            assert_eq!(colour(false, ink), ink);
            assert!(1.05 / (light(Ink::new(rgb(colour(true, ink)))) + 0.05) >= 4.5);
        }
    }

    #[test]
    fn t3_dark_theme() {
        assert_eq!(BG, 0);
        for (c, l, k, h) in [(FG, 0.97, 0., 0.), (SOFT, 0.708, 0., 0.), (PRIMARY, 0.571, 0.21, 264.),
            (WORK, 0.707, 0.165, 254.624), (WAIT, 0.828, 0.189, 84.429), (FAIL, 0.704, 0.191, 22.216), (GOOD, 0.765, 0.177, 163.223)] {
            assert_eq!(rgb(c), lch(l, k, h));
        }
    }
}
