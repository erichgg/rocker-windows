//! What every Rocker window shares: its colours, its text size, and our own icons. Each program that shows a window sets the
//! theme once with [`set`], and every window that has called [`wear!`] follows it, open or not.

mod icons;
mod palette;
pub mod press;

use std::cell::RefCell;
use std::sync::RwLock;

pub use icons::{Basic, Icon, Tool, icon, icon_file, icon_with_dot};
pub use palette::{Palette, Rgb, contrast, graph, palette};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::{PCWSTR, w};

const fn rgb(n: u32) -> Rgb {
    Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

/// A theme that comes with the program. The colours are from design/rocker/src/colours.mjs.
pub struct Theme {
    /// What settings.json calls it. Never changes, whatever it's called on the screen.
    pub id: &'static str,
    pub name: &'static str,
    pub background: Rgb,
    pub accent: Rgb,
    /// The body of each mark.
    pub body: Rgb,
    /// The lit piece of the tools that have a key colour of their own.
    lit: &'static [(Tool, Rgb)],
}

const RED: Rgb = rgb(0xFF4F3A);
/// Rocker's own mark, on dark and on light. Decision (28 December 2026):
/// use one logo in every theme. The other tools' icons still follow the theme.
const ROCKER: [[Rgb; 2]; 2] = [[RED, rgb(0xF4ECDD)], [rgb(0xC41100), rgb(0x1E1D20)]];
const YELLOW: Rgb = rgb(0xFFC53A);
const ORANGE: Rgb = rgb(0xFF8A2B);

/// In the order the Theme page has them. The first is what it starts with, and nothing else about it is special.
pub const THEMES: [Theme; 5] = [
    Theme {
        id: "drum-machine",
        name: "Drum machine",
        background: rgb(0x1B1A1D),
        accent: YELLOW,
        body: rgb(0xF4ECDD),
        lit: &[(Tool::Volume, ORANGE), (Tool::Mic, RED), (Tool::Clipboard, ORANGE)],
    },
    Theme { id: "lit-switch", name: "Lit switch", background: rgb(0x161416), accent: rgb(0xFF4438), body: rgb(0xEDE9E6), lit: &[] },
    Theme { id: "guitar-amp", name: "Guitar amp", background: rgb(0x1A1815), accent: rgb(0xD9B15A), body: rgb(0xF3E9D2), lit: &[] },
    Theme { id: "stage-light", name: "Stage light", background: rgb(0x1D1420), accent: rgb(0xF272D0), body: rgb(0xF6EAF3), lit: &[] },
    Theme { id: "rocking-chair", name: "Rocking chair", background: rgb(0x17201F), accent: rgb(0x8FDCC0), body: rgb(0xEBD9B8), lit: &[] },
];

pub const OWN: &str = "own";
/// The background and accent his own theme starts with, which the Theme page also offers beside ours.
pub const OWN_COLOURS: [Rgb; 2] = [rgb(0x101A3A), rgb(0x8CCBF5)];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    #[default]
    Dark,
    Light,
    Windows,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Text {
    #[default]
    Normal,
    Large,
    Largest,
}

/// What he chose, as settings.json has it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chosen {
    /// One of [`THEMES`], or "own". A name nobody knows, from a newer version, is the first one.
    pub theme: String,
    /// Kept when he goes back to one of ours, so his own colours are still there.
    pub background: Rgb,
    pub accent: Rgb,
    pub mode: Mode,
    pub text: Text,
    /// The keyboard and mousemat take the accent.
    pub lights: bool,
}

impl Default for Chosen {
    fn default() -> Chosen {
        let [background, accent] = OWN_COLOURS;
        Chosen { theme: THEMES[0].id.into(), background, accent, mode: Mode::Dark, text: Text::Normal, lights: false }
    }
}

impl Chosen {
    /// Which of [`THEMES`]. None is his own.
    pub fn ours(&self) -> Option<&'static Theme> {
        if self.theme == OWN { None } else { Some(THEMES.iter().find(|t| t.id == self.theme).unwrap_or(&THEMES[0])) }
    }

    /// The background and the accent in use.
    pub fn colours(&self) -> [Rgb; 2] {
        self.ours().map_or([self.background, self.accent], |t| [t.background, t.accent])
    }

    /// Change one of the two colours. That makes it his own, starting from what he was looking at.
    pub fn recolour(&mut self, background: Option<Rgb>, accent: Option<Rgb>) {
        let [b, a] = self.colours();
        (self.background, self.accent) = (background.unwrap_or(b), accent.unwrap_or(a));
        self.theme = OWN.into();
    }

    pub fn dark(&self) -> bool {
        match self.mode {
            Mode::Dark => true,
            Mode::Light => false,
            Mode::Windows => !windows_is_light(w!("AppsUseLightTheme")),
        }
    }

    pub fn look(&self) -> Look {
        self.look_in(self.dark())
    }

    /// For the programs that draw test pictures: "stage-light", or "stage-light light largest". What isn't said is as usual.
    pub fn from_words(words: &str) -> Chosen {
        let mut chosen = Chosen::default();
        for word in words.split_whitespace() {
            match word {
                "dark" => chosen.mode = Mode::Dark,
                "light" => chosen.mode = Mode::Light,
                "normal" => chosen.text = Text::Normal,
                "large" => chosen.text = Text::Large,
                "largest" => chosen.text = Text::Largest,
                theme => chosen.theme = theme.into(),
            }
        }
        chosen
    }

    /// The theme a test asked for in ROCKER_TRY, for its pictures. Only the try programs call this.
    pub fn set_for_try() {
        if let Ok(words) = std::env::var("ROCKER_TRY") {
            set(&Chosen::from_words(&words));
        }
    }

    pub fn look_in(&self, dark: bool) -> Look {
        let [background, accent] = self.colours();
        let text = match self.text {
            Text::Normal => 1.0,
            Text::Large => 16.0 / 14.0,
            Text::Largest => 18.0 / 14.0,
        };
        Look { colours: palette(background, accent, dark), background, theme: self.ours(), text }
    }
}

/// Everything about how a window looks now.
#[derive(Clone, Copy)]
pub struct Look {
    pub colours: Palette,
    background: Rgb,
    theme: Option<&'static Theme>,
    /// Every text size is multiplied by this.
    pub text: f32,
}

impl Text {
    pub const ALL: [Text; 3] = [Text::Normal, Text::Large, Text::Largest];
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Dark, Mode::Light, Mode::Windows];
}

impl Look {
    /// The lit piece and the body of a tool's mark. On something light, the lit piece goes darker until it can be seen.
    pub fn mark(&self, tool: Tool, dark: bool) -> [Rgb; 2] {
        if tool == Tool::Rocker {
            return ROCKER[usize::from(!dark)];
        }
        let lit = self.theme.and_then(|t| t.lit.iter().find(|l| l.0 == tool)).map_or(self.colours.hot, |l| l.1);
        if dark {
            return [lit, self.theme.map_or_else(|| palette::body(self.colours.hot), |t| t.body)];
        }
        let light = palette(self.background, lit, false);
        [light.hot_text, light.ink]
    }
}

/// Windows keeps two of these: one for apps, and one for the taskbar.
fn windows_is_light(name: PCWSTR) -> bool {
    #[cfg(not(feature = "released"))]
    if std::env::var_os("DESK_CONTROL_FAKE").is_some() {
        return false;
    }
    let (mut light, mut size) = (0u32, 4);
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let got = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_DWORD, None, Some((&raw mut light).cast()), Some(&mut size)) };
    got == ERROR_SUCCESS && light != 0
}

/// Whether the taskbar is light, which is what an icon by the clock has to be seen on.
pub fn light_taskbar() -> bool {
    windows_is_light(w!("SystemUsesLightTheme"))
}

static NOW: RwLock<Option<Look>> = RwLock::new(None);

/// How everything looks now.
pub fn now() -> Look {
    let now = *NOW.read().unwrap_or_else(|e| e.into_inner());
    now.unwrap_or_else(|| Chosen::default().look())
}

/// Use this from here on. It doesn't touch a window: call [`repaint`] on the windows' own thread for that.
pub fn set(chosen: &Chosen) {
    *NOW.write().unwrap_or_else(|e| e.into_inner()) = Some(chosen.look());
}

type Painter = Box<dyn Fn(&Look) -> bool>;

thread_local! {
    static WEARING: RefCell<Vec<Painter>> = const { RefCell::new(Vec::new()) };
}

/// Colour every window that's open on this thread again.
pub fn repaint() {
    let look = now();
    // Taken out while they run, because one may open or close another.
    let mut all = WEARING.take();
    all.retain(|paint| paint(&look));
    WEARING.with_borrow_mut(|w| {
        all.append(w);
        *w = all;
    });
}

#[doc(hidden)]
pub fn follow(paint: Painter) {
    let look = now();
    if paint(&look) {
        WEARING.with_borrow_mut(|w| w.push(paint));
    }
}

/// Give a window the theme, now and each time it changes: `wear!(win, ui::T)`, where `T` is the colours in parts.slint. A
/// window that's gone is forgotten the next time the theme changes.
#[macro_export]
macro_rules! wear {
    ($win:expr, $t:ty) => {{
        $crate::press::lands_where_it_is();
        let clicks = $crate::press::RowClicks::default();
        slint::ComponentHandle::global::<$t>(&$win).on_row_press(move |last, x, y| clicks.down(last, x, y));
        let weak = slint::ComponentHandle::as_weak(&$win);
        $crate::follow(Box::new(move |look| {
            let Some(win) = weak.upgrade() else { return false };
            let colour = |c: $crate::Rgb| slint::Color::from_rgb_u8(c.0, c.1, c.2);
            let (t, p) = (slint::ComponentHandle::global::<$t>(&win), &look.colours);
            t.set_dark(p.dark);
            t.set_panel(colour(p.panel));
            t.set_strip(colour(p.strip));
            t.set_mat(colour(p.mat));
            t.set_title(colour(p.title));
            t.set_row_hover(colour(p.row_hover));
            t.set_rule(colour(p.rule));
            t.set_ctl(colour(p.ctl));
            t.set_ctl_hover(colour(p.ctl_hover));
            t.set_line(colour(p.line));
            t.set_track(colour(p.track));
            t.set_ink(colour(p.ink));
            t.set_soft(colour(p.soft));
            t.set_faint(colour(p.faint));
            t.set_off(colour(p.off));
            t.set_on_ink(colour(p.on_ink));
            t.set_hot(colour(p.hot));
            t.set_on_hot(colour(p.on_hot));
            t.set_hot_hover(colour(p.hot_hover));
            t.set_hot_text(colour(p.hot_text));
            t.set_edge(colour(p.edge));
            t.set_good(colour(p.good));
            t.set_bad(colour(p.bad));
            t.set_graph(slint::ModelRc::from(p.graph().map(colour)));
            t.set_glow(colour(p.light));
            t.set_text(look.text);
            true
        }));
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_can_ask_for_a_theme_in_words() {
        let c = Chosen::from_words("stage-light light largest");
        assert_eq!((c.theme.as_str(), c.mode, c.text), ("stage-light", Mode::Light, Text::Largest));
        assert_eq!(Chosen::from_words(""), Chosen::default());
    }

    #[test]
    fn a_theme_that_isnt_known_is_the_first() {
        let later = Chosen { theme: "from-a-newer-version".into(), ..Chosen::default() };
        assert_eq!(later.ours().unwrap().id, THEMES[0].id);
    }

    #[test]
    fn changing_a_colour_starts_from_what_he_was_looking_at() {
        let mut c = Chosen { theme: "stage-light".into(), ..Chosen::default() };
        c.recolour(None, Some(Rgb(1, 2, 3)));
        assert_eq!((c.ours().is_none(), c.colours()), (true, [rgb(0x1D1420), Rgb(1, 2, 3)]));
        c.theme = "guitar-amp".into();
        assert_eq!(c.accent, Rgb(1, 2, 3), "his own are still there when he goes back to one of ours");
    }

    #[test]
    fn marks_are_the_mockups() {
        let drum = Chosen::default();
        assert_eq!(drum.look_in(true).mark(Tool::Search, true), [YELLOW, rgb(0xF4ECDD)]);
        for t in THEMES.iter().map(|t| t.id).chain([OWN]) {
            let look = Chosen { theme: t.into(), ..Chosen::default() }.look_in(true);
            assert_eq!([look.mark(Tool::Rocker, true), look.mark(Tool::Rocker, false)], ROCKER, "one logo, and not one for each theme");
            let [lit, body] = ROCKER[0];
            assert!(contrast(lit, look.colours.panel) >= 4.5 && contrast(body, look.colours.panel) >= 7.0, "the logo on dark {t}");
            for tool in Tool::ALL {
                let ([lit, body], on) = (look.mark(tool, false), look_light(t));
                assert!(contrast(lit, on) >= 4.5 && contrast(body, on) >= 7.0, "{t} {tool:?} on light");
            }
        }
    }

    fn look_light(theme: &str) -> Rgb {
        Chosen { theme: theme.into(), ..Chosen::default() }.look_in(false).colours.panel
    }
}
