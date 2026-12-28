//! Games whose anti-cheat may mind PawnIO being used. While one runs the app doesn't start the
//! helper, and the helper doesn't open the driver.
//!
//! Why (26 Dec 2026): people report Battlefield 6 being closed by EA's anti-cheat a few minutes into a match while a program
//! kept using PawnIO, and one of them found it stopped once the program let go, with the driver still loaded.
//! Sources in JOIN.md.

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;

/// How a program's name starts, in small letters. First the anti-cheats, which only run beside a game, then the games
/// themselves, for the moment before theirs has started.
const MIND: [&str; 15] = [
    "eaanticheat", "easyanticheat", "beservice", "faceit", "fc26", "fc27", "fortniteclient", "fortnitelauncher", "gta5", "playgtav",
    "escapefromtarkov", "armareforger", "wardogs", "bf6", "bf2042",
];

fn minds(program: &str) -> bool {
    let name = program.to_ascii_lowercase();
    MIND.iter().any(|m| name.starts_with(m))
}

pub fn running() -> Option<String> {
    unsafe {
        let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if all == INVALID_HANDLE_VALUE {
            // Not knowing counts as a game: a light can wait.
            return Some("a program that couldn't be named".into());
        }
        let mut one = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..std::mem::zeroed() };
        let mut found = None;
        let mut more = Process32FirstW(all, &mut one);
        while more != 0 && found.is_none() {
            let end = one.szExeFile.iter().position(|&c| c == 0).unwrap_or(one.szExeFile.len());
            found = Some(String::from_utf16_lossy(&one.szExeFile[..end])).filter(|n| minds(n));
            more = Process32NextW(all, &mut one);
        }
        CloseHandle(all);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_games_and_their_anti_cheats() {
        let his = ["FC27.exe", "FC27_Trial.exe", "EAAntiCheat.GameServiceLauncher.exe", "eaanticheat.gameservice.exe", "FortniteClient-Win64-Shipping.exe"];
        let more = ["FortniteClient-Win64-Shipping_EAC_EOS.exe", "EasyAntiCheat_EOS.exe", "BEService.exe", "GTA5.exe", "GTA5_Enhanced.exe", "PlayGTAV.exe"];
        his.into_iter().chain(more).for_each(|n| assert!(minds(n), "{n}"));
        ["Desk Control.exe", "EABackgroundService.exe", "EADesktop.exe", "explorer.exe", "steam.exe"].into_iter().for_each(|n| assert!(!minds(n), "{n}"));
    }

    #[test]
    fn the_list_of_programs_can_be_read() {
        assert_ne!(running().as_deref(), Some("a program that couldn't be named"));
    }
}
