//! Windows Dynamic Lighting paints devices itself while it's on, and then a colour from here won't hold.
//! This only looks, and turns it off when he presses the button.

use std::ptr::{null, null_mut};

use desk_control::error::{Error, Result};
use desk_control::fake;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::*;

const LIGHTING: &str = "Software\\Microsoft\\Lighting";
const SWITCH: &str = "AmbientLightingEnabled";
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn read(key: &str) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    let status = unsafe {
        let out = &mut value as *mut u32 as *mut _;
        RegGetValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(SWITCH).as_ptr(), RRF_RT_REG_DWORD, null_mut(), out, &mut size)
    };
    (status == ERROR_SUCCESS).then_some(value)
}

fn device_keys() -> Vec<String> {
    let mut out = Vec::new();
    let mut key: HKEY = null_mut();
    unsafe {
        let path = wide(&format!("{LIGHTING}\\Devices"));
        if RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut key) != ERROR_SUCCESS {
            return out;
        }
        for i in 0.. {
            let (mut name, mut len) = ([0u16; 256], 256u32);
            if RegEnumKeyExW(key, i, name.as_mut_ptr(), &mut len, null(), null_mut(), null_mut(), null_mut()) != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&name[..len as usize]));
        }
        RegCloseKey(key);
    }
    out
}

/// The devices of his that Windows is lighting now, such as "keyboard". None when it isn't in the way.
pub fn in_the_way() -> Option<String> {
    if let Some(folder) = fake::folder() {
        return std::fs::read_to_string(folder.join("windows-lighting.txt")).ok().map(|t| t.trim().to_string());
    }
    if read(LIGHTING)? == 0 {
        return None;
    }
    // Windows keeps a line for every port a device was ever on, each with a switch of its own.
    let on: Vec<String> = device_keys().into_iter().filter(|k| read(&format!("{LIGHTING}\\Devices\\{k}")) != Some(0)).collect();
    // Removed devices remain in the registry. A stale key must not block the
    // current PC or suggest turning off Windows lighting on an unrelated desk.
    if on.is_empty() { return None }
    let attached = desk_control::hid::enumerate();
    let held: Vec<&str> = desk_control::look::LightId::ALL.into_iter().filter(|&light| {
        attached.iter().any(|device| {
            if !device.controls_light(light) { return false }
            let id = format!("VID_{:04X}&PID_{:04X}", device.vid, device.pid);
            on.iter().any(|key| key.to_ascii_uppercase().contains(&id))
        })
    }).map(|light| light.name()).collect();
    (!held.is_empty()).then(|| held.join(" and "))
}

/// The same switch as Settings > Personalisation > Dynamic Lighting.
pub fn turn_off() -> Result<()> {
    if let Some(folder) = fake::folder() {
        let _ = std::fs::remove_file(folder.join("windows-lighting.txt"));
        return Ok(());
    }
    let off = 0u32;
    let status = unsafe {
        let data = &off as *const u32 as *const _;
        RegSetKeyValueW(HKEY_CURRENT_USER, wide(LIGHTING).as_ptr(), wide(SWITCH).as_ptr(), REG_DWORD, data, 4)
    };
    if status == ERROR_SUCCESS && read(LIGHTING) == Some(0) {
        Ok(())
    } else {
        Err(Error::Windows { what: "turning Windows Dynamic Lighting off", code: status })
    }
}
