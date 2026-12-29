//! His looks on the menu Windows shows for a right-click on the taskbar button. Windows keeps the menu itself, so it
//! works for a pinned icon with nothing running. Each line starts this program for a moment, with the look's name.

use std::fs;
use std::path::Path;

use desk_control::error::{Error, Result};
use desk_control::fake;
use desk_control::look::{Colour, Effect, LightId, Look, Looks};
use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface, PCWSTR, w};

use crate::rows::second_colour;
use crate::scene::{main_colour, rainbow};

pub const LOOK: &str = "--look";
pub const OFF: &str = "--lights-off";
const FOLDER: &str = "taskbar";

/// One line of the menu.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    name: String,
    asks: String,
    square: Square,
}

/// The small square before a look's name.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Square {
    One(Colour),
    Two(Colour, Colour),
    Rainbow,
    Empty,
}

pub fn lines(looks: &Looks) -> Vec<Line> {
    let look = |(name, look): (&String, &Look)| Line { name: name.clone(), asks: format!("{LOOK} {}", quoted(name)), square: square(look) };
    let off = Line { name: "Lights off".into(), asks: OFF.into(), square: Square::Empty };
    looks.iter().map(look).chain([off]).collect()
}

fn square(look: &Look) -> Square {
    let lit: Vec<_> = LightId::ALL.into_iter().filter_map(|id| look.get(id)).filter(|l| l.effect != Effect::Off).collect();
    if lit.iter().any(|l| rainbow(l)) {
        return Square::Rainbow;
    }
    let mut colours = lit.iter().flat_map(|l| [Some(main_colour(l)), second_colour(l)]).flatten();
    match colours.next() {
        None => Square::Empty,
        Some(first) => colours.find(|c| *c != first).map_or(Square::One(first), |other| Square::Two(first, other)),
    }
}

/// As one word on a command line, whatever is in it.
fn quoted(text: &str) -> String {
    let (mut out, mut slashes) = (String::from("\""), 0);
    for c in text.chars() {
        if c == '"' {
            out.extend(std::iter::repeat_n('\\', slashes + 1)); // a quote, and any slashes before it, need one each
        }
        slashes = if c == '\\' { slashes + 1 } else { 0 };
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes));
    out + "\""
}

/// Make the menu say this. The squares are kept as files in `home`, because Windows draws them later by itself.
pub fn write(home: &Path, lines: &[Line]) -> Result<()> {
    let folder = home.join(FOLDER);
    let failed = |e: std::io::Error| Error::Settings(format!("can't write to {}: {e}", folder.display()));
    fs::create_dir_all(&folder).map_err(failed)?;
    let wanted: Vec<String> = lines.iter().map(|l| l.square.file()).collect();
    for (line, file) in lines.iter().zip(&wanted) {
        let path = folder.join(file);
        if !path.exists() {
            fs::write(path, line.square.ico()).map_err(failed)?;
        }
    }
    if fake::on() {
        let text: String = lines.iter().zip(&wanted).map(|(l, f)| format!("{} | {} | {f}\n", l.name, l.asks)).collect();
        fs::write(home.join("taskbar.txt"), text).map_err(failed)?;
    } else {
        with_com(|| commit(None, &folder, lines))?;
    }
    // Only now, because the old menu needed them.
    clear(&folder, &wanted).map_err(failed)
}

/// Takes away the squares the menu doesn't use now, and no other file.
fn clear(folder: &Path, wanted: &[String]) -> std::io::Result<()> {
    let old = fs::read_dir(folder)?.flatten().map(|f| f.path());
    old.filter(|p| !wanted.iter().any(|w| p.ends_with(w)) && ours(p)).for_each(|p| drop(fs::remove_file(p)));
    Ok(())
}

/// Whether it's one of our squares: by its name, and by how each of them starts. One that was cut off can be empty.
/// app\install.ps1 goes by the same.
fn ours(path: &Path) -> bool {
    let colour = |s: &str| s.len() == 6 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'));
    let name = path.file_name().and_then(|n| n.to_str()?.strip_suffix(".ico")).unwrap_or_default();
    let named = matches!(name, "off" | "rainbow") || (name.split('-').count() <= 2 && name.split('-').all(colour));
    named && fs::read(path).is_ok_and(|b| b.starts_with(&[0, 0, 1, 0, 5, 0]) || b.iter().all(|b| *b == 0))
}

/// For the uninstaller.
pub fn remove() -> Result<()> {
    with_com(|| unsafe { CoCreateInstance::<_, ICustomDestinationList>(&DestinationList, None, CLSCTX_INPROC_SERVER)?.DeleteList(PCWSTR::null()) })
}

fn with_com(job: impl FnOnce() -> windows::core::Result<()>) -> Result<()> {
    let done = unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().and_then(|_| {
            let done = job();
            CoUninitialize();
            done
        })
    };
    done.map_err(|e| Error::Windows { what: "the taskbar menu", code: e.code().0 as u32 })
}

/// `id` is which program's menu it is. Without one, Windows goes by the program's own path.
fn commit(id: Option<&HSTRING>, folder: &Path, lines: &[Line]) -> windows::core::Result<()> {
    let program = HSTRING::from(std::env::current_exe().unwrap_or_default().as_path());
    unsafe {
        let list: ICustomDestinationList = CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        if let Some(id) = id {
            list.SetAppID(id)?;
        }
        let mut room = 0;
        let taken_off: IObjectArray = list.BeginList(&mut room)?;
        // Windows refuses a list with a line he has just taken off by hand.
        let taken_off: Vec<String> = (0..taken_off.GetCount()?).filter_map(|i| asks(&taken_off.GetAt(i).ok()?)).collect();
        let all: IObjectCollection = CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
        // "Lights off" is last, and it's always one of the ones that fit.
        let looks = lines.len().saturating_sub(1).min((room as usize).max(2) - 1);
        for line in lines[..looks].iter().chain(lines.last()).filter(|l| !taken_off.contains(&l.asks)) {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&program)?;
            link.SetArguments(&HSTRING::from(&line.asks))?;
            link.SetIconLocation(&HSTRING::from(folder.join(line.square.file()).as_path()), 0)?;
            let store: IPropertyStore = link.cast()?;
            store.SetValue(&PKEY_Title, &PROPVARIANT::from(line.name.as_str()))?;
            store.Commit()?;
            all.AddObject(&link)?;
        }
        // With recent items switched off in Windows, sections of our own aren't allowed. Its "Tasks" one always is.
        if all.GetCount()? > 0 && list.AppendCategory(w!("Looks"), &all).is_err() {
            list.AddUserTasks(&all)?;
        }
        list.CommitList()
    }
}

fn asks(link: &IShellLinkW) -> Option<String> {
    let mut text = [0; 1024];
    unsafe { link.GetArguments(&mut text).ok()? };
    Some(String::from_utf16_lossy(&text[..text.iter().position(|c| *c == 0)?]))
}

impl Square {
    /// Named by what's on it, because Windows keeps a picture once it has read it.
    fn file(self) -> String {
        match self {
            Square::One(a) => format!("{a}.ico"),
            Square::Two(a, b) => format!("{a}-{b}.ico"),
            Square::Rainbow => "rainbow.ico".into(),
            Square::Empty => "off.ico".into(),
        }
    }

    /// The colour at a place from 0 to 1, or None where it's clear.
    fn at(self, x: f32, y: f32) -> Option<Colour> {
        const ROUND: f32 = 0.2;
        const LINE: f32 = 0.08;
        // How far inside the rounded edge this is.
        let past = |v: f32| ((v - 0.5).abs() - (0.5 - ROUND)).max(0.0);
        let straight = 0.5 - (x - 0.5).abs().max((y - 0.5).abs());
        let inside = if past(x) > 0.0 && past(y) > 0.0 { ROUND - past(x).hypot(past(y)) } else { straight };
        if inside < 0.0 {
            return None;
        }
        Some(match self {
            Square::One(a) => a,
            Square::Two(a, b) => if x < 0.5 { a } else { b },
            Square::Rainbow => {
                const ALL: [Colour; 6] = [Colour(255, 50, 50), Colour(255, 205, 45), Colour(50, 220, 90), Colour(45, 220, 250), Colour(50, 90, 255), Colour(170, 60, 255)];
                ALL[((x * 6.0) as usize).min(5)]
            }
            // Seen on a light menu and on a dark one.
            Square::Empty => return (inside < LINE).then_some(Colour(0x8C, 0x8C, 0x8C)),
        })
    }

    fn ico(self) -> Vec<u8> {
        const SIZES: [u8; 5] = [16, 20, 24, 32, 48];
        let pictures = SIZES.map(|n| self.png(n as u32));
        let mut file = vec![0, 0, 1, 0, SIZES.len() as u8, 0];
        let mut start = 6 + 16 * SIZES.len();
        for (n, png) in SIZES.iter().zip(&pictures) {
            file.extend([*n, *n, 0, 0, 1, 0, 32, 0]);
            file.extend((png.len() as u32).to_le_bytes());
            file.extend((start as u32).to_le_bytes());
            start += png.len();
        }
        file.extend(pictures.concat());
        file
    }

    fn png(self, n: u32) -> Vec<u8> {
        const FINE: u32 = 4; // each pixel is this many looks across, for smooth corners
        let mut pixels = Vec::with_capacity((n * n * 4) as usize);
        for (y, x) in (0..n).flat_map(|y| (0..n).map(move |x| (y, x))) {
            let spot = |i: u32, at: u32| (at as f32 + (i as f32 + 0.5) / FINE as f32) / n as f32;
            let seen: Vec<Colour> = (0..FINE * FINE).filter_map(|i| self.at(spot(i % FINE, x), spot(i / FINE, y))).collect();
            let mean = |part: fn(&Colour) -> u8| (seen.iter().map(|c| part(c) as usize).sum::<usize>() / seen.len().max(1)) as u8;
            pixels.extend([mean(|c| c.0), mean(|c| c.1), mean(|c| c.2), (seen.len() * 255 / (FINE * FINE) as usize) as u8]);
        }
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, n, n);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().and_then(|mut w| w.write_image_data(&pixels)).expect("a picture in memory can always be written");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use desk_control::look::Light;

    #[test]
    fn a_look_shows_its_own_colours() {
        let (cyan, violet) = (Colour(0, 0xDC, 0xFF), Colour(0x7B, 0x3D, 0xFF));
        let light = |effect| Light { effect, brightness: None };
        assert_eq!(square(&Look::all(light(Effect::Solid(cyan)))), Square::One(cyan));
        assert_eq!(square(&Look::all(light(Effect::Breathing(vec![cyan, violet])))), Square::Two(cyan, violet));
        assert_eq!(square(&Look::all(light(Effect::Spectrum))), Square::Rainbow);
        assert_eq!(square(&Look::all(light(Effect::Off))), Square::Empty);
    }

    #[test]
    fn any_name_is_one_word() {
        assert_eq!(quoted("Movie night"), r#""Movie night""#);
        assert_eq!(quoted(r#"a "b" c\"#), r#""a \"b\" c\\""#);
        assert_eq!(quoted(r#"a\"b"#), r#""a\\\"b""#);
    }

    #[test]
    fn only_squares_of_ours_are_cleared() {
        let folder = std::env::temp_dir().join(format!("desk-taskbar-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir(&folder).unwrap();
        let (cyan, violet) = (Colour(0, 0xDC, 0xFF), Colour(0x7B, 0x3D, 0xFF));
        let all = [Square::One(cyan), Square::Two(cyan, violet), Square::Rainbow, Square::Empty];
        all.iter().for_each(|s| fs::write(folder.join(s.file()), s.ico()).unwrap());
        fs::write(folder.join("FFFFFF.ico"), "").unwrap(); // cut off before its first byte
        // Somebody else's: one with a name of ours, a real icon, and one that isn't an icon at all.
        fs::write(folder.join("FF0000.ico"), "his own").unwrap();
        fs::write(folder.join("my icon.ico"), Square::Rainbow.ico()).unwrap();
        fs::write(folder.join("notes.txt"), "his notes").unwrap();
        clear(&folder, &[Square::One(cyan).file()]).unwrap();
        let mut left: Vec<String> = fs::read_dir(&folder).unwrap().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["00DCFF.ico", "FF0000.ico", "my icon.ico", "notes.txt"]);
        fs::remove_dir_all(folder).unwrap();
    }

    /// The real thing, on a menu of its own that no program has, and gone again after.
    #[test]
    fn windows_takes_the_menu() {
        let id = HSTRING::from(format!("DeskControl.Test.{}", std::process::id()));
        let look = Look::all(Light::solid(Colour(0, 0xDC, 0xFF)));
        let mut looks = Looks::default();
        (0..30).for_each(|n| looks.put(&format!("Look \"{n}\""), look.clone()));
        let folder = std::env::temp_dir();
        with_com(|| {
            commit(Some(&id), &folder, &lines(&looks))?;
            commit(Some(&id), &folder, &lines(&Looks::default()))?;
            unsafe { CoCreateInstance::<_, ICustomDestinationList>(&DestinationList, None, CLSCTX_INPROC_SERVER)?.DeleteList(&id) }
        })
        .unwrap();
    }
}
