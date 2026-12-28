//! What Windows runs in place of its Task Manager while that's switched on (takeover.rs). It asks the tray for This PC, and
//! opens Windows' own Task Manager when nothing has shown after two seconds.
//!
//!     "Rocker Starter.exe" C:\Windows\System32\Taskmgr.exe /4
//!
//! It's a program of its own so an update to the app can't lock it, move it, or break it. What it does is
//! `takeover::starter`, so tests/takeover.rs can run the same thing without this file having been built first.
#![windows_subsystem = "windows"]

fn main() {
    // Windows may start this one as an administrator, so wherever it is, it only loads Windows' own DLLs.
    desk_control::place::system_dlls_only();
    std::process::exit(desk_control::takeover::starter(&desk_control::takeover::command_line()));
}
