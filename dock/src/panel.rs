use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_LWIN};
use windows::Win32::Foundation::{SetLastError, GetLastError, WIN32_ERROR};

pub fn windows_panel(key: u8) -> (usize, u32) {
    let input = |key, up| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() } },
    };
    let key = VIRTUAL_KEY(key.into());
    let gesture = [input(VK_LWIN, false), input(key, false), input(key, true), input(VK_LWIN, true)];
    // Safety: this only runs after a real dock or Quick control was invoked.
    unsafe { SetLastError(WIN32_ERROR(0)); }
    let sent = unsafe { SendInput(&gesture, size_of::<INPUT>() as i32) } as usize;
    let error = unsafe { GetLastError().0 };
    if sent > 0 && sent < gesture.len() {
        // Windows accepted only part of the sequence. Release both keys so neither stays down.
        unsafe { SendInput(&gesture[2..], size_of::<INPUT>() as i32); }
    }
    (sent, error)
}
