//! What the window says: each device's state in words, looks as little pictures, and colours by name.

use desk_control::error::Error;
use desk_control::live::Shown;
use desk_control::look::{Colour, Direction, Effect, Light, LightId, Look};
use slint::{Color, Model, ModelRc, SharedString, VecModel};

use crate::scene::{main_colour, rainbow};
use crate::{Device, LightView, LookRow, Paint};

pub fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

/// The same list with only the rows that changed swapped, so what's under the pointer isn't rebuilt.
/// None when it has to be a new list.
pub fn refresh<T: Clone + PartialEq + 'static>(now: &ModelRc<T>, items: &[T]) -> Option<()> {
    if now.row_count() != items.len() {
        return None;
    }
    for (i, item) in items.iter().enumerate() {
        if now.row_data(i).as_ref() != Some(item) {
            now.set_row_data(i, item.clone());
        }
    }
    Some(())
}

pub fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

pub fn effect_name(effect: &str) -> SharedString {
    match effect {
        "solid" => "One colour".into(),
        "painted" => "Paint keys".into(),
        _ => capital(effect).into(),
    }
}

pub fn effect_tip(effect: &str) -> SharedString {
    match effect {
        "reactive" => "Keys light up as you press them",
        "wheel" => "Colours turn around the middle of the keyboard",
        "spectrum" => "All lights change colour together",
        _ => "",
    }
    .into()
}

pub fn paint(c: Colour, on: bool) -> Paint {
    Paint { name: c.label().into(), hex: c.to_string().into(), colour: color(c), on }
}

pub fn color(c: Colour) -> Color {
    Color::from_rgb_u8(c.0, c.1, c.2)
}

fn inside(c: Colour) -> String {
    c.label().to_lowercase()
}

pub fn describe(l: &Light) -> String {
    let text = match &l.effect {
        Effect::Off => return "Off".into(),
        Effect::Solid(c) => c.label(),
        Effect::Reactive { colour, .. } => format!("Reactive, {}", inside(*colour)),
        Effect::Breathing(cs) | Effect::Starlight(cs, _) => {
            let colours: Vec<_> = cs.iter().map(|c| inside(*c)).collect();
            let name = capital(l.effect.name());
            if colours.is_empty() { format!("{name}, random colours") } else { format!("{name}, {}", colours.join(" and ")) }
        }
        Effect::Wave(d, _) | Effect::Wheel(d, _) => {
            let (name, way) = (capital(l.effect.name()), if *d == Direction::Left { "left" } else { "right" });
            format!("{name}, {} {way}", if name == "Wave" { "moving" } else { "turning" })
        }
        Effect::Spectrum => "Spectrum".into(),
        Effect::Painted(_) => "Painted keys".into(),
    };
    match l.brightness {
        Some(b) if b < 100 => format!("{text}, {b}%"),
        _ => text,
    }
}

/// What kind of thing it is, as its tab says it.
pub fn kind(id: LightId) -> &'static str {
    match id {
        LightId::Keyboard => "Keyboard",
        LightId::Mousemat => "Mousemat",
        LightId::Board => "Motherboard",
        LightId::Ram => "Memory",
    }
}

pub fn device(v: &LightView, held: bool) -> Device {
    let name = match v.id {
        LightId::Keyboard => "BlackWidow V4 X",
        LightId::Mousemat => "Goliathus",
        LightId::Board => "Aura controller",
        LightId::Ram => "Memory lights",
    };
    let (state, wrong) = match &v.state {
        Some(Err(Error::NotFound(_))) if v.id == LightId::Ram => ("Memory lights unavailable".into(), "unavailable"),
        Some(Err(Error::NotFound(_))) => ("Not plugged in".into(), "not plugged in"),
        _ if held => ("Lit by Windows".into(), "lit by Windows"),
        None => ("Looking for it".into(), ""),
        Some(Err(_)) => ("Not answering".into(), "not answering"),
        Some(Ok(Shown { light: Some(l), note: Some(note), .. })) => (format!("{}, {note}", describe(l)), ""),
        Some(Ok(Shown { light: Some(l), .. })) => (describe(l), ""),
        Some(Ok(Shown { note: Some(note), .. })) => (capital(note), ""),
        Some(Ok(_)) => ("Colour not set here yet".into(), ""),
    };
    let light = v.light().filter(|l| l.effect != Effect::Off && wrong.is_empty());
    let first = light.map_or(Color::default(), |l| color(main_colour(l)));
    let (dot, second) = match light.map(|l| (&l.effect, rainbow(l))) {
        None => ("dark", first),
        Some((_, true)) => ("rainbow", first),
        Some((Effect::Breathing(cs) | Effect::Starlight(cs, _), _)) if cs.is_empty() => ("rainbow", first),
        Some(_) => light.and_then(second_colour).map_or(("plain", first), |c| ("half", color(c))),
    };
    Device {
        name: if v.gone() { kind(v.id).into() } else { name.into() },
        kind: kind(v.id).to_lowercase().into(),
        state: state.into(),
        gone: v.gone(),
        wrong: wrong.into(),
        dot: dot.into(),
        first,
        second,
    }
}

/// The other colour of a light that has two.
pub fn second_colour(l: &Light) -> Option<Colour> {
    match &l.effect {
        Effect::Breathing(cs) | Effect::Starlight(cs, _) => cs.get(1).copied(),
        Effect::Painted(p) => p.accent(),
        _ => None,
    }
}

/// A look in small. A light it doesn't have is drawn dark.
pub fn look_row(name: &str, look: &Look, in_use: bool) -> LookRow {
    let of = |id: LightId| match look.get(id) {
        Some(l) if l.effect != Effect::Off => color(main_colour(l)),
        _ => Color::from_rgb_u8(0x2A, 0x2A, 0x2E),
    };
    let keys = look.get(LightId::Keyboard);
    let other = keys.and_then(|l| if let Effect::Painted(p) = &l.effect { p.accent() } else { None });
    LookRow {
        name: name.into(),
        in_use,
        keys: of(LightId::Keyboard),
        keys_rainbow: keys.is_some_and(rainbow),
        keys_two: other.is_some(),
        keys_other: other.map_or(Color::default(), color),
        keys_shade: keys.and_then(|l| l.brightness).unwrap_or(100) as f32 / 100.0,
        mat: of(LightId::Mousemat),
        board: of(LightId::Board),
    }
}

/// The look is what's on now, as far as anyone can tell.
pub fn is_on(look: &Look, lights: &[LightView]) -> bool {
    lights.iter().all(|v| match (look.get(v.id), v.light()) {
        (Some(want), Some(now)) => {
            want.effect == now.effect && want.brightness.is_none_or(|b| now.brightness.is_none_or(|n| n == b))
        }
        _ => true,
    })
}

/// Jobs that are a key combination underneath, and the ones whose names wouldn't say it.
const JOBS: [(&str, &str); 19] = [
    ("Left click", "left"),
    ("Right click", "right"),
    ("Middle click", "middle"),
    ("Scroll left", "tilt-left"),
    ("Scroll right", "tilt-right"),
    ("DPI up", "dpi-up"),
    ("DPI down", "dpi-down"),
    ("Next DPI level", "dpi-cycle"),
    ("Default DPI", "dpi-default"),
    ("DPI shift", "dpi-shift"),
    ("Next profile", "profile-cycle"),
    ("Next profile", "profile-next"),
    ("Previous profile", "profile-previous"),
    ("Play or pause", "play-pause"),
    ("Copy", "ctrl+c"),
    ("Paste", "ctrl+v"),
    ("Undo", "ctrl+z"),
    ("Task view", "win+tab"),
    ("Nothing", "disabled"),
];

/// A mouse button's job in words, from its name in the mouse's memory.
pub fn job(name: &str) -> String {
    if let Some((words, _)) = JOBS.iter().find(|(_, n)| *n == name) {
        return words.to_string();
    }
    match name {
        n if n.eq_ignore_ascii_case("unknown (900b0000)") => "G-Shift".into(),
        n if n.starts_with("unknown") => "Something else".into(),
        keys if keys.contains('+') => key_words(keys).join("+"),
        other => capital(&other.replace('-', " ")),
    }
}

/// And back again, for one he picked from the list.
pub fn job_name(words: &str) -> String {
    let known = JOBS.iter().find(|(w, _)| *w == words);
    known.map_or_else(|| words.to_lowercase().replace(' ', "-"), |(_, n)| n.to_string())
}

/// "ctrl+page-up" as Ctrl and Page up.
pub fn key_words(keys: &str) -> Vec<String> {
    keys.split('+').map(|k| capital(&k.replace('-', " "))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use desk_control::onboard::Action;

    #[test]
    fn says_what_a_light_is_doing() {
        let cyan = Colour(0, 0xDC, 0xFF);
        let light = |effect, brightness| describe(&Light { effect, brightness });
        assert_eq!(light(Effect::Solid(cyan), Some(100)), "Cyan");
        assert_eq!(light(Effect::Solid(Colour(1, 2, 3)), Some(40)), "Blue, 40%");
        assert_eq!(light(Effect::Breathing(vec![cyan, Colour(0x7B, 0x3D, 0xFF)]), None), "Breathing, cyan and violet");
        assert_eq!(light(Effect::Off, Some(40)), "Off");
    }

    /// A list that reads the wheel itself goes three lines for every little move of a trackpad. `Rolls` and `Blank` in
    /// parts.slint do it right, and so does the volume slider beside them. The mouse test only shows which way it turned.
    #[test]
    fn only_the_shared_rule_reads_the_wheel() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut found = Vec::new();
        for folder in std::fs::read_dir(&root).unwrap().flatten() {
            for file in std::fs::read_dir(folder.path().join("ui")).into_iter().flatten().flatten().map(|f| f.path()) {
                if file.extension().is_some_and(|e| e == "slint") {
                    let reads = std::fs::read_to_string(&file).unwrap().replace('_', "-").matches("scroll-event").count();
                    if reads > 0 { found.push((file.file_name().unwrap().to_string_lossy().into_owned(), reads)); }
                }
            }
        }
        found.sort();
        // The one in touch.slint is the big slider, and it asks `Wheel.turn` just as the ordinary one in parts.slint does.
        assert_eq!(found, [("parts.slint".into(), 2), ("touch.slint".into(), 1), ("window.slint".into(), 1)], "use Rolls or Blank, and say what to do in `rolled`");
    }

    #[test]
    fn every_job_in_the_list_can_be_stored_and_read_back() {
        let list = include_str!("../ui/window.slint");
        let groups = list.lines().filter(|l| l.contains("jobs: [")).flat_map(|l| l.split("jobs: [").nth(1));
        let jobs: Vec<&str> = groups.flat_map(|g| g.split('"').skip(1).step_by(2)).collect();
        assert_eq!(jobs.len(), 23);
        for words in jobs.into_iter().filter(|j| *j != "Keys you press") {
            let action = Action::parse(&job_name(words)).unwrap();
            assert_eq!(job(&action.name()), words);
        }
        assert_eq!(job("ctrl+shift+s"), "Ctrl+Shift+S");
        assert_eq!(job("ctrl+page-up"), "Ctrl+Page up");
    }
}
