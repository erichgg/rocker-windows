//! The Theme tab: which theme, the two colours behind it, light or dark, the text size, and the lights that follow the
//! accent. The page itself is ui/theme.slint, after design/rocker/picker.png.

use desk_control::look::{Colour, Effect, Light, LightId, Look};
use rocker_theme::{Chosen, Mode, OWN, OWN_COLOURS, Rgb, THEMES, Text, Tool, palette};
use slint::{Color, ComponentHandle, Image, SharedPixelBuffer};

use super::Editor;
use crate::rows::{capital, model};
use crate::{DeskWindow, Theme, ThemeCard, message};

/// The lights that take the accent.
const FOLLOW: [LightId; 2] = [LightId::Keyboard, LightId::Mousemat];
/// The six icons the page shows, in the numbers ui/theme.slint asks for them by.
const TOOLS: [Tool; 7] = Tool::ALL;

fn colour(c: Rgb) -> Color {
    Color::from_rgb_u8(c.0, c.1, c.2)
}

fn rgb(c: Color) -> Rgb {
    Rgb(c.red(), c.green(), c.blue())
}

/// Which theme a card is: ours in their order, then his own.
fn id(card: i32) -> &'static str {
    usize::try_from(card).ok().and_then(|n| THEMES.get(n)).map_or(OWN, |t| t.id)
}

fn preview_program<T>(seen: &std::cell::Cell<bool>, fake: bool, read: impl FnOnce() -> Option<T>) -> Option<T> {
    if seen.replace(true) || fake { None } else { read() }
}

/// A program of his that plays sound, for the volume in the preview: its name, and its own picture. Read from its file.
fn a_program() -> Option<(&'static str, Image)> {
    let folder = |name: &str| std::env::var(name).unwrap_or_default();
    let known = [
        ("Spotify", format!("{}/Spotify/Spotify.exe", folder("APPDATA"))),
        ("Firefox", format!("{}/Mozilla Firefox/firefox.exe", folder("ProgramFiles"))),
        ("Steam", format!("{}/Steam/steam.exe", folder("ProgramFiles(x86)"))),
        ("Edge", format!("{}/Microsoft/Edge/Application/msedge.exe", folder("ProgramFiles(x86)"))),
    ];
    known.into_iter().find_map(|(name, file)| {
        let p = desk_tools::program::picture(&file, 0, 44)?;
        Some((name, Image::from_rgba8_premultiplied(SharedPixelBuffer::clone_from_slice(&p.rgba, p.size as u32, p.size as u32))))
    })
}

impl Editor {
    /// Fill the page. Only when what it shows has changed, because its pictures are drawn again each time.
    pub(super) fn show_theme(&self, ui: &DeskWindow) {
        let chosen = self.settings.borrow().theme.clone();
        let dark = chosen.dark();
        if self.theme_shown.borrow().as_ref() == Some(&(chosen.clone(), dark)) {
            return;
        }
        let theme = ui.global::<Theme>();
        let cards = THEMES.iter().map(|t| (t.id, t.name)).chain([(OWN, "Your own")]).map(|(id, name)| {
            let p = Chosen { theme: id.into(), ..chosen.clone() }.look_in(dark).colours;
            ThemeCard { name: name.into(), panel: colour(p.panel), strip: colour(p.strip), ink: colour(p.ink), ctl: colour(p.ctl), hot: colour(p.hot), edge: colour(p.edge) }
        });
        theme.set_cards(model(cards.collect()));
        let ours = chosen.ours().and_then(|o| THEMES.iter().position(|t| t.id == o.id));
        theme.set_chosen(ours.unwrap_or(THEMES.len()) as i32);
        let [background, accent] = chosen.colours();
        // Ours, the one his own starts with, and the one in use when it's none of those.
        let offered = |which: usize| {
            let mut all: Vec<Rgb> = THEMES.iter().map(|t| [t.background, t.accent][which]).chain([OWN_COLOURS[which]]).collect();
            all.extend(Some([background, accent][which]).filter(|now| !all.contains(now)));
            all
        };
        theme.set_backgrounds(model(offered(0).into_iter().map(colour).collect()));
        theme.set_backgrounds_light(model(offered(0).into_iter().map(|b| colour(palette(b, accent, false).panel)).collect()));
        theme.set_accents(model(offered(1).into_iter().map(colour).collect()));
        theme.set_background(colour(background));
        theme.set_accent(colour(accent));
        theme.set_background_hex(background.to_string().into());
        theme.set_accent_hex(accent.to_string().into());
        theme.set_light(!dark);
        theme.set_mode(Mode::ALL.iter().position(|m| *m == chosen.mode).unwrap_or(0) as i32);
        theme.set_text(Text::ALL.iter().position(|t| *t == chosen.text).unwrap_or(0) as i32);
        theme.set_lights(chosen.lights);
        // Where each colour is on the field. A dark colour has few steps, so the place he pointed at is kept as it was.
        let place = |c: Rgb| match self.theme_aim.get() {
            Some((aimed, hue, sat)) if aimed == c => (hue, sat),
            _ => {
                let c = colour(c).to_hsva();
                (c.hue, c.saturation)
            }
        };
        let ((bh, bs), (ah, a_s)) = (place(background), place(accent));
        (theme.set_background_hue(bh), theme.set_background_sat(bs), theme.set_accent_hue(ah), theme.set_accent_sat(a_s));
        theme.set_version(theme.get_version().wrapping_add(1));
        *self.theme_shown.borrow_mut() = Some((chosen, dark));
    }

    /// The first time the page is opened: the program in its preview. Nothing is read from the drive before that.
    pub fn theme_opened(&self, ui: &DeskWindow) {
        let theme = ui.global::<Theme>();
        if let Some((name, picture)) = preview_program(&self.theme_seen, desk_control::fake::on(), a_program) {
            (theme.set_app(picture), theme.set_app_name(name.into()), theme.set_has_app(true));
        }
    }

    /// One of our own icons, in a card's theme or the one that's on, this many pixels across.
    pub fn theme_mark(&self, card: i32, tool: i32, pixels: usize) -> Image {
        let chosen = self.settings.borrow().theme.clone();
        let dark = chosen.dark();
        let look = if card < 0 { chosen.look_in(dark) } else { Chosen { theme: id(card).into(), ..chosen }.look_in(dark) };
        let tool = usize::try_from(tool).ok().and_then(|n| TOOLS.get(n)).copied().unwrap_or(Tool::Rocker);
        let mark = rocker_theme::icon(tool, &look, dark, pixels.clamp(1, 512) as u32);
        Image::from_rgba8(SharedPixelBuffer::clone_from_slice(&mark.rgba, mark.size, mark.size))
    }

    /// One finished change to the theme. Undo takes it back whole, lights and all.
    fn retheme(&self, ui: &DeskWindow, what: &str, change: impl Fn(&mut Chosen) + Send + 'static) {
        let note = format!("theme: {what}");
        self.commit(ui, what, || {
            let before = self.settings.borrow().theme.clone();
            self.edit(Some(note), move |s| change(&mut s.theme));
            self.lights_follow(ui, &before);
        });
    }

    pub fn theme_picked(&self, ui: &DeskWindow, card: i32) {
        let id = id(card);
        let now = self.settings.borrow().theme.clone();
        if now.ours().map_or(OWN, |t| t.id) != id {
            self.retheme(ui, "theme", move |c| c.theme = id.into());
        }
    }

    /// A new background (1) or accent (2), which makes the theme his own.
    pub fn theme_colour(&self, ui: &DeskWindow, which: i32, to: Color) {
        let to = rgb(to);
        if !(1..=2).contains(&which) || self.settings.borrow().theme.colours()[which as usize - 1] == to {
            return;
        }
        self.retheme(ui, if which == 1 { "background" } else { "accent" }, move |c| recolour(c, which, to));
    }

    pub fn theme_hex(&self, ui: &DeskWindow, which: i32, text: &str) {
        if text.trim().is_empty() || !(1..=2).contains(&which) {
            return;
        }
        match text.parse::<Rgb>() {
            Ok(c) => self.theme_colour(ui, which, colour(c)),
            Err(e) => message(ui, &capital(&e), true),
        }
    }

    /// He's taken hold of the field. Until he lets go, the colour changes here and nowhere else.
    pub fn theme_held(&self, which: i32) {
        self.take_hold();
        let now = self.settings.borrow().theme.colours()[(which == 2) as usize];
        // The field is every hue and strength. How dark the colour is stays as it was, within what suits it: a background
        // is dark, and an accent is bright enough to tell its hue.
        let value = colour(now).to_hsva().value;
        self.theme_value.set(if which == 2 { value.clamp(0.55, 1.0) } else { value.clamp(0.1, 0.28) });
    }

    pub fn theme_moved(&self, ui: &DeskWindow, which: i32, hue: f32, sat: f32) {
        if !(1..=2).contains(&which) || self.hold.borrow().is_none() {
            return;
        }
        let to = rgb(Color::from_hsva(hue, sat, self.theme_value.get(), 1.0));
        self.theme_aim.set(Some((to, hue, sat)));
        recolour(&mut self.settings.borrow_mut().theme, which, to);
        self.show(ui);
    }

    /// He's let go, so it's one change: in the file, in every other window, on the lights, and for Undo.
    pub fn theme_let_go(&self, ui: &DeskWindow) {
        let Some(before) = self.hold.borrow().as_ref().map(|was| was.settings.theme.clone()) else { return };
        let now = self.settings.borrow().theme.clone();
        if now != before {
            let to = now.clone();
            self.edit(Some("theme: colour".into()), move |s| s.theme = to.clone());
            self.lights_follow(ui, &before);
        }
        self.let_go(ui, "colour of the theme");
    }

    pub fn theme_mode(&self, ui: &DeskWindow, n: i32) {
        let Some(mode) = usize::try_from(n).ok().and_then(|n| Mode::ALL.get(n)).copied() else { return };
        if self.settings.borrow().theme.mode != mode {
            self.retheme(ui, "light or dark", move |c| c.mode = mode);
        }
    }

    pub fn theme_text(&self, ui: &DeskWindow, n: i32) {
        let Some(text) = usize::try_from(n).ok().and_then(|n| Text::ALL.get(n)).copied() else { return };
        if self.settings.borrow().theme.text != text {
            self.retheme(ui, "text size", move |c| c.text = text);
        }
    }

    pub fn theme_lights(&self, ui: &DeskWindow) {
        self.retheme(ui, "lights follow the theme", |c| c.lights = !c.lights);
    }

    /// The keyboard and the mousemat take the accent when the switch goes on, and again each time the accent changes. When
    /// it goes off, they go back to what they had before it went on.
    fn lights_follow(&self, ui: &DeskWindow, before: &Chosen) {
        let now = self.settings.borrow().theme.clone();
        let light = |c: &Chosen| c.look_in(true).colours.light;
        let here: Vec<LightId> = self.lights.borrow().iter().filter(|v| !v.gone() && FOLLOW.contains(&v.id)).map(|v| v.id).collect();
        let lit = |c: Rgb| Light { effect: Effect::Solid(Colour(c.0, c.1, c.2)), brightness: None };
        match (before.lights, now.lights) {
            (false, true) => {
                let mut had = Look::default();
                let on = self.look_now();
                FOLLOW.into_iter().for_each(|id| had.set(id, on.get(id).cloned()));
                self.edit(None, move |s| s.before_accent = had.clone());
                self.give(ui, &here.iter().map(|id| (*id, lit(light(&now)))).collect::<Vec<_>>());
            }
            (true, true) if light(before) != light(&now) => self.give(ui, &here.iter().map(|id| (*id, lit(light(&now)))).collect::<Vec<_>>()),
            (true, false) => {
                let had = self.settings.borrow().before_accent.clone();
                self.give(ui, &here.iter().filter_map(|id| Some((*id, had.get(*id)?.clone()))).collect::<Vec<_>>());
                self.edit(None, |s| s.before_accent = Look::default());
            }
            _ => {}
        }
    }
}

fn recolour(theme: &mut Chosen, which: i32, to: Rgb) {
    if which == 1 { theme.recolour(Some(to), None) } else { theme.recolour(None, Some(to)) }
}

#[cfg(test)]
mod tests {
    use super::preview_program;
    use std::cell::Cell;

    #[test]
    fn theme_fixture_keeps_the_placeholder_without_reading_an_app() {
        let unexpected = || -> Option<&'static str> { panic!("looked up an installed program") };
        assert_eq!(preview_program(&Cell::new(false), true, unexpected), None);
        let seen = Cell::new(false);
        assert_eq!(preview_program(&seen, false, || Some("sample")), Some("sample"));
        assert_eq!(preview_program(&seen, false, unexpected), None);
    }
}
