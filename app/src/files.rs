//! Windows' own Save and Open boxes, for keeping a look in a file.

use std::path::PathBuf;
use std::ptr::null;
use std::thread;

use desk_control::fake;
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::single;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Ask where, on a thread of its own so the lights keep answering, then call `then`. A test gets a file in its
/// own folder instead of a box.
pub fn ask(save_as: Option<&str>, then: impl FnOnce(PathBuf) + Send + 'static) {
    let name: String = save_as.unwrap_or_default().chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '-' } else { c }).collect();
    if let Some(folder) = fake::folder() {
        return then(folder.join("look.json"));
    }
    let (saving, owner) = (save_as.is_some(), single::ours().map_or(0, |w| w as isize));
    thread::spawn(move || {
        let mut path = [0u16; 1024];
        name.encode_utf16().take(200).enumerate().for_each(|(i, c)| path[i] = c);
        let kinds = wide("Rocker look (*.json)\0*.json\0");
        let ending = wide("json");
        let mut ask = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: owner as *mut _,
            lpstrFilter: kinds.as_ptr(),
            lpstrFile: path.as_mut_ptr(),
            nMaxFile: path.len() as u32,
            lpstrDefExt: ending.as_ptr(),
            Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_HIDEREADONLY | if saving { OFN_OVERWRITEPROMPT } else { OFN_FILEMUSTEXIST },
            ..Default::default()
        };
        if unsafe { if saving { GetSaveFileNameW(&mut ask) } else { GetOpenFileNameW(&mut ask) } } != 0 {
            let end = path.iter().position(|c| *c == 0).unwrap_or(0);
            then(PathBuf::from(String::from_utf16_lossy(&path[..end])));
        }
    });
}

/// Public Rocker only starts its own companion. The separate per-user
/// installation belongs to the private build. Fixtures stay in their folder.
pub fn pc_map() -> Option<PathBuf> {
    let exe = if desk_control::PRIVATE_BUILD {
        let root = fake::folder().or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))?;
        root.join(r"Programs\PC map\PC map.exe")
    } else if let Some(root) = fake::folder() {
        root.join("Rocker Map.exe")
    } else {
        std::env::current_exe().ok()?.with_file_name("Rocker Map.exe")
    };
    (exe.is_absolute() && exe.is_file()).then_some(exe)
}

/// All four views ship together. Only the optional standalone app needs ready files.
fn supports(exe: &std::path::Path, marker: &str) -> bool {
    !desk_control::PRIVATE_BUILD || exe.with_file_name(marker).is_file()
}

pub fn calendar() -> bool {
    !desk_control::PRIVATE_BUILD && pc_map().is_some()
}

pub fn library() -> bool {
    pc_map().is_some_and(|exe| supports(&exe, "library.ready"))
}

pub fn roadmap() -> bool {
    pc_map().is_some_and(|exe| supports(&exe, "roadmap.ready"))
}

/// Check again at the click in case it's been removed since the window opened.
/// A second start brings its own window back to the front, on the view it was asked for.
pub fn open_pc_map(view: &str) -> std::io::Result<bool> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let Some(exe) = pc_map() else { return Ok(false) };
    let (arg, note) = match view {
        "map" => (None, "open PC map"),
        "library" if supports(&exe, "library.ready") => (Some("--library"), "open Library"),
        "roadmap" if supports(&exe, "roadmap.ready") => (Some("--roadmap"), "open Roadmap"),
        "calendar" if !desk_control::PRIVATE_BUILD => (Some("--calendar"), "open Calendar"),
        _ => return Ok(true), // The program remains, but this view is no longer available.
    };
    if let Some(folder) = fake::folder() {
        fake::note(&folder, note);
        return Ok(true);
    }
    desk_control::running_map::may_take_front(&exe);
    match Command::new(exe).args(arg).creation_flags(0x0800_0000)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// The page of Windows settings with the switch for each icon by the clock.
pub fn open_taskbar_settings() {
    open_settings("ms-settings:taskbar");
}

/// A page of Windows settings, by its own name.
pub fn open_settings(page: &str) {
    if let Some(folder) = fake::folder() {
        let _ = std::fs::write(folder.join("opened.txt"), page);
        return;
    }
    unsafe { ShellExecuteW(std::ptr::null_mut(), wide("open").as_ptr(), wide(page).as_ptr(), null(), null(), SW_SHOWNORMAL) };
}
