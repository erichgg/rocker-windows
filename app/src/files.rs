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

/// The page of Windows settings with the switch for each icon by the clock.
pub fn open_taskbar_settings() {
    if let Some(folder) = fake::folder() {
        let _ = std::fs::write(folder.join("opened.txt"), "ms-settings:taskbar");
        return;
    }
    unsafe { ShellExecuteW(std::ptr::null_mut(), wide("open").as_ptr(), wide("ms-settings:taskbar").as_ptr(), null(), null(), SW_SHOWNORMAL) };
}
