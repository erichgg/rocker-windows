//! What a program is called, what its picture looks like, and which one started it.

use std::collections::HashMap;
use std::ffi::c_void;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO, PrivateExtractIconsW};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

/// Web pages inside another app. The app that started them is the one he knows.
const INSIDE: [&str; 3] = ["msedgewebview2.exe", "steamwebhelper.exe", "cefsharp.browsersubprocess.exe"];

/// All of this PC's memory, and how much of it is used, in bytes.
pub fn memory() -> Option<(u64, u64)> {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    Some((m.ullTotalPhys, m.ullTotalPhys - m.ullAvailPhys))
}

/// The file a running program was started from. None once it has quit.
pub fn path_of(id: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
        let (mut path, mut length) = ([0u16; 1024], 1024);
        let done = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length);
        let _ = CloseHandle(process);
        done.ok()?;
        Some(String::from_utf16_lossy(&path[..length as usize]))
    }
}

/// The app a running program belongs to. For web pages inside an app, that's whichever program started them.
pub fn app_of(id: u32) -> Option<String> {
    let own = path_of(id)?;
    if !is_inside(&own) {
        return Some(own);
    }
    let parents = parents();
    let mut at = id;
    for _ in 0..8 {
        let Some(&parent) = parents.get(&at) else { break };
        match path_of(parent) {
            Some(path) if !is_inside(&path) => return Some(path),
            Some(_) => at = parent,
            None => break,
        }
    }
    Some(own)
}

fn is_inside(path: &str) -> bool {
    INSIDE.contains(&file_name(path).to_lowercase().as_str())
}

pub fn file_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

pub fn parents() -> HashMap<u32, u32> {
    let mut found = HashMap::new();
    unsafe {
        let Ok(all) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let mut one = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(all, &mut one).is_ok();
        while more {
            found.insert(one.th32ProcessID, one.th32ParentProcessID);
            more = Process32NextW(all, &mut one).is_ok();
        }
        let _ = CloseHandle(all);
    }
    found
}

/// What the program's own file says it's called, or its file name without the ending.
pub fn name_of(path: &str) -> String {
    let file = file_name(path);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    ["FileDescription", "ProductName"]
        .iter()
        .filter_map(|field| says(path, field))
        .find(|name| !name.eq_ignore_ascii_case(file))
        .unwrap_or_else(|| stem.to_string())
}

/// One line out of the program's own description of itself.
pub fn says(path: &str, field: &str) -> Option<String> {
    unsafe {
        let name = HSTRING::from(path);
        let size = GetFileVersionInfoSizeW(&name, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&name, None, size, data.as_mut_ptr() as *mut c_void).ok()?;
        let query = |what: PCWSTR| {
            let (mut at, mut length) = (std::ptr::null_mut(), 0);
            VerQueryValueW(data.as_ptr() as *const c_void, what, &mut at, &mut length).as_bool().then_some((at, length as usize)).filter(|(p, n)| !p.is_null() && *n > 0)
        };
        let (languages, bytes) = query(w!("\\VarFileInfo\\Translation"))?;
        let languages = std::slice::from_raw_parts(languages as *const [u16; 2], bytes / 4);
        languages.iter().find_map(|[language, page]| {
            let (text, length) = query(PCWSTR(HSTRING::from(format!("\\StringFileInfo\\{language:04x}{page:04x}\\{field}")).as_ptr()))?;
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(text as *const u16, length));
            let text = text.trim_end_matches('\0').trim().to_string();
            (!text.is_empty()).then_some(text)
        })
    }
}

/// Square, four bytes a pixel, with the colour already multiplied by how solid it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub size: usize,
    pub rgba: Vec<u8>,
}

/// The program's own picture, about this many pixels across. `which` is the number after the comma in "app.exe,3".
/// None when it has none, or can't be read.
pub fn picture(path: &str, which: i32, size: usize) -> Option<Picture> {
    unsafe {
        // The path goes in a fixed box of 260 letters, and a longer one has no picture.
        let mut name = [0u16; 260];
        let wide: Vec<u16> = path.encode_utf16().collect();
        name.get_mut(..wide.len()).filter(|_| wide.len() < 260)?.copy_from_slice(&wide);
        let mut icon = [HICON::default()];
        let found = PrivateExtractIconsW(&name, which, size as i32, size as i32, Some(&mut icon), None, 0);
        if found == 0 || found == u32::MAX || icon[0].is_invalid() {
            return None;
        }
        let picture = pixels(icon[0], size);
        let _ = DestroyIcon(icon[0]);
        picture
    }
}

/// The dots of a bitmap that's this many across, blue first.
unsafe fn bits(bitmap: HBITMAP, size: usize) -> Option<Vec<u8>> {
    unsafe {
        if bitmap.is_invalid() {
            return None;
        }
        let mut head = BITMAPINFO::default();
        head.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: size as i32, biHeight: -(size as i32), biPlanes: 1, biBitCount: 32, ..Default::default() };
        let mut bits = vec![0u8; size * size * 4];
        let dc = CreateCompatibleDC(None);
        let lines = GetDIBits(dc, bitmap, 0, size as u32, Some(bits.as_mut_ptr() as *mut c_void), &mut head, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        (lines == size as i32).then_some(bits)
    }
}

/// A picture the shell drew. Its colours are meant to be multiplied by how solid they are already, but some apps hand
/// over ones that aren't. A colour stronger than its own solidness gives those away.
pub fn from_bitmap(bitmap: HBITMAP, size: usize) -> Option<Picture> {
    let mut rgba = unsafe { bits(bitmap, size) }?;
    let plain = rgba.chunks_exact(4).any(|p| p[..3].iter().any(|c| *c > p[3]));
    for p in rgba.chunks_exact_mut(4) {
        p.swap(0, 2);
        if plain {
            let a = p[3] as u16;
            p[..3].iter_mut().for_each(|c| *c = (*c as u16 * a / 255) as u8);
        }
    }
    rgba.chunks_exact(4).any(|p| p[3] != 0).then_some(Picture { size, rgba })
}

unsafe fn pixels(icon: HICON, size: usize) -> Option<Picture> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(icon, &mut info).ok()?;
        let (colour, mask) = (bits(info.hbmColor, size), bits(info.hbmMask, size));
        for b in [info.hbmColor, info.hbmMask] {
            if !b.is_invalid() {
                let _ = DeleteObject(b.into());
            }
        }
        let mut rgba = colour?;
        // An old one says what's see-through in a second picture, not in this one.
        if rgba.iter().skip(3).step_by(4).all(|a| *a == 0) {
            rgba.chunks_exact_mut(4).zip(mask?.chunks_exact(4)).for_each(|(p, m)| p[3] = if m[0] == 0 { 255 } else { 0 });
        }
        for p in rgba.chunks_exact_mut(4) {
            p.swap(0, 2);
            let a = p[3] as u16;
            p[..3].iter_mut().for_each(|c| *c = (*c as u16 * a / 255) as u8);
        }
        Some(Picture { size, rgba })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_says_what_it_is() {
        let notepad = "C:\\Windows\\explorer.exe";
        assert_eq!(name_of(notepad), "Windows Explorer");
        let one = picture(notepad, 0, 48).expect("it has a picture");
        assert_eq!(one.rgba.len(), 48 * 48 * 4);
        assert_eq!(name_of("C:\\not\\here\\Some Game.exe"), "Some Game");
        assert_eq!(picture("C:\\not\\here.exe", 0, 32), None);
        assert_eq!(app_of(std::process::id()), path_of(std::process::id()));
        assert_eq!(path_of(u32::MAX), None);
    }
}
