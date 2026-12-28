//! The task that puts the lights back at sign-in. install.ps1 adds it, and -Uninstall takes it away.

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

use desk_control::fake;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// Is it there? A copy that was never installed has no task, so it shouldn't offer a switch for one.
pub fn installed() -> bool {
    if let Some(folder) = fake::folder() {
        return folder.join("sign-in-task.txt").exists();
    }
    let ask = Command::new("schtasks.exe")
        .args(["/query", "/tn", desk_control::place::NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    ask.is_ok_and(|s| s.success())
}
