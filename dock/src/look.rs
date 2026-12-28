//! Rocker’s shared palette and the shapes specific to the dock.

use std::cell::RefCell;
use std::sync::Arc;

use rocker_theme::{Basic, Chosen, Rgb, Tool};
use crate::draw::{Colour, Part, Picture, Stroked};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Theme {
    DrumMachine,
    LitSwitch,
    GuitarAmp,
    StageLight,
    RockingChair,
}

impl Theme {
    pub const ALL: [Theme; 5] = [Theme::DrumMachine, Theme::LitSwitch, Theme::GuitarAmp, Theme::StageLight, Theme::RockingChair];

    pub fn name(self) -> &'static str {
        ["Drum machine", "Lit switch", "Guitar amp", "Stage light", "Rocking chair"][self as usize]
    }

    /// The word for it on the command line and in the settings file.
    pub fn key(self) -> &'static str {
        ["drum-machine", "lit-switch", "guitar-amp", "stage-light", "rocking-chair"][self as usize]
    }

    pub fn from_key(key: &str) -> Option<Theme> {
        Theme::ALL.into_iter().find(|t| t.key() == key)
    }
}

/// Every colour the dock uses, by what it's for. The names are the palette's.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub light: bool,
    pub panel: Colour,
    pub ctl: Colour,
    pub ctl_hover: Colour,
    pub line: Colour,
    pub ink: Colour,
    pub soft: Colour,
    pub edge: Colour,
    pub hot_text: Colour,
    pub bad: Colour,
    pub mat: Colour,
    /// The solid piece of our own icons.
    pub body: Colour,
    /// The lit piece of File Explorer, Settings, Terminal, and the Recycle Bin.
    pub lit: Colour,
    /// The lit piece of Start's mark.
    pub start: Colour,
    /// How strong the shadow under each piece is.
    pub shadow: f32,
    theme: Option<&'static str>,
    background: Rgb,
    accent: Rgb,
}

impl Look {
    pub fn of(theme: Theme, light: bool) -> Look {
        Self::chosen(&Chosen { theme: theme.key().into(), ..Chosen::default() }, light)
    }

    pub fn chosen(style: &Chosen, light: bool) -> Look {
        let shared = style.look_in(!light);
        let p = shared.colours;
        let [start, _] = shared.mark(Tool::Rocker, !light);
        let [_, body] = shared.mark(Tool::Search, !light);
        let colour = |Rgb(r, g, b)| Colour::hex(u32::from_be_bytes([0, r, g, b]));
        let [background, accent] = style.colours();
        Look {
            light,
            panel: colour(p.panel), ctl: colour(p.ctl), ctl_hover: colour(p.ctl_hover),
            line: colour(p.line), ink: colour(p.ink), soft: colour(p.soft), edge: colour(p.edge),
            hot_text: colour(p.hot_text), bad: colour(p.bad), mat: colour(p.mat),
            body: colour(body), lit: colour(if light { p.hot_text } else { p.hot }), start: colour(start),
            shadow: if light { 0.24 } else { 0.60 },
            theme: style.ours().map(|theme| theme.id), background, accent,
        }
    }

    pub fn start_icon(&self, size: u32) -> Arc<Picture> {
        type Cached = Option<((Colour, Colour, u32), Arc<Picture>)>;
        thread_local! { static START: RefCell<Cached> = const { RefCell::new(None) }; }
        let key = (self.start, self.body, size);
        START.with(|cache| {
            let mut cache = cache.borrow_mut();
            if let Some((_, image)) = cache.as_ref().filter(|(at, _)| *at == key) {
                return image.clone();
            }
            let style = Chosen { theme: self.theme.unwrap_or(rocker_theme::OWN).into(), background: self.background, accent: self.accent, ..Chosen::default() };
            let icon = rocker_theme::icon(Tool::Rocker, &style.look_in(!self.light), !self.light, size);
            let mut pixels = icon.rgba;
            for pixel in pixels.chunks_exact_mut(4) {
                let alpha = pixel[3] as u16;
                for channel in &mut pixel[..3] {
                    *channel = ((*channel as u16 * alpha + 127) / 255) as u8;
                }
            }
            let image = Arc::new(Picture { wide: size, tall: size, pixels });
            *cache = Some((key, image.clone()));
            image
        })
    }
}

/// The corner mark's colours are the same in every theme, so no theme can make it look like something else.
pub const CORNER_RED: Colour = Colour::hex(0xC4281A);
pub const CORNER_DARK: Colour = Colour::hex(0x17181C);

/// The drawings that are ours. Everything else on the dock is a real app's own icon.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Mark {
    FileExplorer,
    Settings,
    Terminal,
    RecycleBin,
    Mic,
    Network,
    Wifi,
    Sound,
    Bell,
    /// The arrow that opens the tray icons.
    Arrow,
    Close,
    Plus,
    Pin,
}

/// How a mark is coloured: in the theme's two colours, or flat in one, as by the clock.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tint {
    Two { lit: Colour, body: Colour },
    Flat(Colour),
}

/// The pieces of a mark, and the size of the grid it was drawn on. From design/brand2/src/icons.mjs and
/// design/windows-look/src/marks.mjs, as they are. The thin ones are Lucide's (ISC licence), as in search/src/icons.rs.
fn shapes(mark: Mark) -> (&'static [(&'static str, bool)], f32, Option<f32>) {
    // Each piece is its outline and whether it's the lit one. The last number is a stroke's width, for the thin ones.
    match mark {
        Mark::FileExplorer => (Basic::Explorer.parts(), 16.0, None),
        Mark::Settings => (Basic::Settings.parts(), 16.0, None),
        Mark::Terminal => (Basic::Terminal.parts(), 16.0, None),
        Mark::RecycleBin => (Basic::RecycleBin.parts(), 16.0, None),
        Mark::Mic => (
            &[
                ("M5 3A3 3 0 0 1 11 3V6A3 3 0 0 1 5 6Z", true),
                ("M1 6H3Q3 11 8 11T13 6H15Q15 11.9 9.5 12.8V14H11Q12 14 12 15T11 16H5Q4 16 4 15T5 14H6.5V12.8Q1 11.9 1 6Z", false),
            ],
            16.0,
            None,
        ),
        Mark::Network => (
            &[
                ("M5.2 1Q5.2 0 6.2 0H9.8Q10.8 0 10.8 1V4Q10.8 5 9.8 5H6.2Q5.2 5 5.2 4Z", true),
                ("M2 9Q2 7 4 7H12Q14 7 14 9V11H15Q16 11 16 12V15Q16 16 15 16H11Q10 16 10 15V12Q10 11 11 11H12V9H4V11H5Q6 11 6 12V15Q6 16 5 16H1Q0 16 0 15V12Q0 11 1 11H2Z", false),
            ],
            16.0,
            None,
        ),
        Mark::Wifi => (
            &[("M8 11.8A1.7 1.7 0 1 1 8 15.2A1.7 1.7 0 1 1 8 11.8Z", true), ("M0 5.4Q8 -1.8 16 5.4L14.1 7.6Q8 2.4 1.9 7.6ZM3.4 9.3Q8 5.4 12.6 9.3L10.8 11.4Q8 9.2 5.2 11.4Z", false)],
            16.0,
            None,
        ),
        Mark::Sound => (
            &[("M11 2Q16 3.2 16 8T11 14V11Q13 10.4 13 8T11 5Z", true), ("M0 6.5Q0 5 1.5 5H3.6L7.2 1.7Q9 0 9 2.4V13.6Q9 16 7.2 14.3L3.6 11H1.5Q0 11 0 9.5Z", false)],
            16.0,
            None,
        ),
        Mark::Bell => (&[("M5 13.5H11Q10.6 16 8 16T5 13.5Z", true), ("M8 0Q13 0 13 5V8L14.8 10.4Q15.4 11.5 14.2 11.5H1.8Q.6 11.5 1.2 10.4L3 8V5Q3 0 8 0Z", false)], 16.0, None),
        Mark::Arrow => (&[("M18 15l-6 -6l-6 6", false)], 24.0, Some(2.0)),
        Mark::Close => (&[("M18 6L6 18M6 6l12 12", false)], 24.0, Some(2.0)),
        Mark::Plus => (&[("M5 12h14M12 5v14", false)], 24.0, Some(2.0)),
        Mark::Pin => (
            &[("M12 17v5M9 10.76a2 2 0 0 1 -1.11 1.79l-1.78 0.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1 -1v-0.76a2 2 0 0 0 -1.11 -1.79l-1.78 -0.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1 -1a2 2 0 0 0 0 -4H8a2 2 0 0 0 0 4a1 1 0 0 1 1 1z", false)],
            24.0,
            Some(2.0),
        ),
    }
}

/// How much of its box a mark fills, so ours sit level with real apps' icons. From the mockup's `marks.mjs`.
pub fn fill_of(mark: Mark) -> f32 {
    match mark {
        Mark::Settings => 1.0,
        Mark::FileExplorer => 0.94,
        Mark::Terminal | Mark::RecycleBin => 0.93,
        Mark::Arrow | Mark::Close | Mark::Plus | Mark::Pin => 1.0,
        _ => 0.94,
    }
}

/// A mark's pieces in colour, ready to draw, and the grid they're on.
pub fn mark(mark: Mark, tint: Tint) -> (Vec<Part>, f32) {
    let (pieces, grid, stroke) = shapes(mark);
    let parts = pieces
        .iter()
        .map(|&(path, lit)| Part {
            path,
            colour: match tint {
                Tint::Flat(c) => c,
                Tint::Two { lit: l, body } => {
                    if lit {
                        l
                    } else {
                        body
                    }
                }
            },
            stroke: stroke.map(|width| Stroked { width }),
        })
        .collect();
    (parts, grid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_colours_are_the_design_tables() {
        let d = Look::of(Theme::DrumMachine, false);
        assert_eq!((d.panel, d.ink, d.edge, d.bad), (Colour::hex(0x1B1A1D), Colour::hex(0xF2F1ED), Colour::hex(0xFFC53A), Colour::hex(0xFF8066)));
        assert_eq!((d.body, d.start, d.lit), (Colour::hex(0xF4ECDD), Colour::hex(0xFF4F3A), Colour::hex(0xFFC53A)));
        let l = Look::of(Theme::RockingChair, true);
        assert_eq!((l.panel, l.soft, l.hot_text, l.mat), (Colour::hex(0xF1F4F4), Colour::hex(0x505D5B), Colour::hex(0x1E6F58), Colour::hex(0xE9EDEC)));
        assert_eq!((l.body, l.start), (l.ink, Colour::hex(0xC41100)), "in light the body is the ink, and the logo is the same in every theme");
        assert!(l.shadow < d.shadow);
    }

    #[test]
    fn lit_switch_keeps_its_red_apart_from_the_mic_red() {
        for light in [false, true] {
            let l = Look::of(Theme::LitSwitch, light);
            assert_ne!(l.edge, l.bad);
            assert_ne!(l.edge, CORNER_RED);
        }
    }

    #[test]
    fn every_theme_has_a_key_that_reads_back() {
        for t in Theme::ALL {
            assert_eq!(Theme::from_key(t.key()), Some(t));
        }
        assert_eq!(Theme::from_key("nope"), None);
    }

    #[test]
    fn every_mark_has_pieces() {
        for m in [Mark::FileExplorer, Mark::Settings, Mark::Terminal, Mark::RecycleBin, Mark::Mic, Mark::Network, Mark::Wifi, Mark::Sound, Mark::Bell, Mark::Arrow, Mark::Close, Mark::Plus, Mark::Pin] {
            let (parts, grid) = mark(m, Tint::Flat(Colour::WHITE));
            assert!(!parts.is_empty() && grid >= 16.0, "{m:?}");
        }
    }
}
