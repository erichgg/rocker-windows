//! Where this copy of the program is, and where his things are kept. Both answers come from Windows, and never from a
//! variable that whoever started the program could have set.
//!
//! Decision (26 Dec 2026): the installed program is in Program Files, where only an administrator can change it, and his
//! settings, logs, and histories are in a folder of his own. Only a copy in Program Files ever asks Windows for
//! administrator rights. Before, the program was in a folder any program of his could write to, so the one Windows asked
//! him about could have been swapped for another.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW, SetDefaultDllDirectories};
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows_sys::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath};
use windows_sys::core::GUID;

/// What the installed program is called, and the folder of his that holds his things.
pub const NAME: &str = "Rocker";
/// The app's own file, beside the starter.
pub const PROGRAM: &str = "Rocker.exe";

/// One of Windows' own folders, as Windows names it for him.
fn known(folder: &GUID) -> Option<PathBuf> {
    let mut path = std::ptr::null_mut();
    // SAFETY: Windows fills `path` with text it owns until CoTaskMemFree, which is called on every way out, and the text
    // is only read up to its ending zero.
    unsafe {
        let found = SHGetKnownFolderPath(folder, 0, std::ptr::null_mut(), &mut path) == 0 && !path.is_null();
        let text = found.then(|| {
            let length = (0..).take_while(|i| *path.add(*i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(path, length))
        });
        CoTaskMemFree(path as *const _);
        text.map(PathBuf::from)
    }
}

/// Program Files, as Windows has it written down where only an administrator can change it. It's read from there and not
/// asked from the shell, because this is the first thing the program does, before the rule on DLLs below is set, and the
/// shell may bring in DLLs of its own to answer.
fn program_files() -> Option<PathBuf> {
    registry_text(r"SOFTWARE\Microsoft\Windows\CurrentVersion", "ProgramFilesDir").map(PathBuf::from)
}

fn registry_text(key: &str, value: &str) -> Option<String> {
    let mut text = [0u16; 520];
    let mut size = (text.len() * 2) as u32;
    let (key, value) = (crate::pc::read::wide(key), crate::pc::read::wide(value));
    // SAFETY: both names end in zero, `text` is `size` bytes long, and Windows writes no more than that and says how much.
    let code = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), text.as_mut_ptr().cast(), &mut size) };
    let length = text.iter().position(|c| *c == 0)?;
    (code == 0 && length > 0).then(|| String::from_utf16_lossy(&text[..length]))
}

/// Whether `program` is somewhere inside `folder`. By whole folder names, so "Program Files Other" isn't inside "Program Files".
pub fn under(program: &Path, folder: &Path) -> bool {
    let names = |p: &Path| p.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>();
    let (program, folder) = (names(program), names(folder));
    !folder.is_empty() && program.len() > folder.len() && program[..folder.len()] == folder[..]
}

/// Whether this copy is in Program Files. One that isn't never asks for administrator rights, and never uses them.
pub fn protected() -> bool {
    // Never infer installed privileges or consult the live installation in a fixture.
    #[cfg(not(feature = "released"))]
    if crate::fake::asked().is_some() {
        return false;
    }
    static IS: OnceLock<bool> = OnceLock::new();
    *IS.get_or_init(|| match (std::env::current_exe(), program_files()) {
        (Ok(me), Some(files)) => under(&me, &files),
        _ => false,
    })
}

/// Whether Installed apps points at this installed copy. Portable copies and fixtures need no entry.
pub fn registered() -> Option<bool> {
    if !protected() { return None; }
    let exe = std::env::current_exe().ok()?;
    let folder = exe.parent()?;
    let key = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Rocker";
    Some(registry_text(key, "DisplayName").as_deref() == Some(NAME)
        && registry_text(key, "InstallLocation").is_some_and(|value| value.eq_ignore_ascii_case(&folder.to_string_lossy()))
        && registry_text(key, "DisplayIcon").is_some_and(|value| value.eq_ignore_ascii_case(&folder.join(PROGRAM).to_string_lossy()))
        && registry_text(key, "UninstallString").is_some())
}

/// Where the settings, logs, and histories are for the program at `program`: his own folder for a copy in Program Files,
/// and the program's own folder for any other, such as one that was just built.
pub fn home_for(program: &Path) -> PathBuf {
    match (program_files(), known(&FOLDERID_LocalAppData)) {
        (Some(files), Some(his)) if under(program, &files) => his.join(NAME),
        _ => crate::settings::home_of(program),
    }
}

/// From here on, a DLL asked for by name is looked for in Windows' own folder and nowhere else, so one planted beside the
/// program is never loaded. The DLLs the program is linked to are covered by a flag in build.rs. Both are from wisp
/// (MIT, see THIRD-PARTY.md in the source package).
pub fn system_dlls_only() {
    // SAFETY: one call with a constant, which changes only where this process looks for DLLs.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// A function from one of Windows' DLLs that the program isn't linked to, taken from Windows' own folder whichever copy
/// this is.
///
/// Decision (26 Dec 2026): wtsapi32.dll is reached this way and never linked to. The flag in build.rs covers only the
/// DLLs our own programs name. A DLL of Windows' that has no such flag of its own finds its DLLs the old way, beside the
/// program first, and wtsapi32.dll is one: linked to it, the app took a planted sspicli.dll before its first line ran.
/// tests\dlls.rs caught that, and fails again if a DLL like it is ever linked to.
pub fn from_windows(dll: &str, function: &std::ffi::CStr) -> Option<unsafe extern "system" fn() -> isize> {
    // SAFETY: both names end in zero. The DLL is never let go of, so the function stays good for as long as the
    // program runs.
    unsafe {
        let found = LoadLibraryExW(crate::pc::read::wide(dll).as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if found.is_null() { None } else { GetProcAddress(found, function.as_ptr().cast()) }
    }
}

/// What each program does first, before anything that could bring a DLL in. Decision (26 Dec 2026), as wisp does it: a copy in Program Files keeps Windows' usual
/// search, because nobody but an administrator can plant a DLL there, and other programs' parts that Windows loads into
/// ours (a file's picture, a way of typing) may need DLLs from their own folders. Every other copy looks in Windows' own
/// folder only.
pub fn guard_dlls() {
    if !protected() {
        system_dlls_only();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_means_whole_folder_names() {
        let files = Path::new(r"C:\Program Files");
        assert!(under(Path::new(r"C:\Program Files\Rocker\Rocker.exe"), files));
        assert!(under(Path::new(r"c:\program files\rocker\Rocker Starter.exe"), files));
        assert!(!under(Path::new(r"C:\Program Files Other\Rocker\Rocker.exe"), files));
        assert!(!under(Path::new(r"C:\Program Files"), files), "the folder itself isn't inside itself");
        assert!(!under(Path::new(r"D:\Program Files\Rocker\Rocker.exe"), files));
        assert!(!under(Path::new(r"C:\Fixtures\Program Files\Rocker\Rocker.exe"), files));
        assert!(!under(Path::new(r"C:\anything.exe"), Path::new("")));
    }

    #[test]
    fn his_things_are_in_his_own_folder_only_for_a_copy_in_program_files() {
        let files = program_files().unwrap();
        let his = known(&FOLDERID_LocalAppData).unwrap();
        // The registry's answer and the shell's are the same folder, which is also the one install.ps1 asks .NET for.
        let shell = known(&windows_sys::Win32::UI::Shell::FOLDERID_ProgramFiles).unwrap();
        assert!(files.to_string_lossy().eq_ignore_ascii_case(&shell.to_string_lossy()), "{files:?} and {shell:?}");
        assert_eq!(home_for(&files.join("Rocker").join(PROGRAM)), his.join("Rocker"));
        // A copy anywhere else keeps everything beside itself, as a test's copy and a built one always have.
        let built = Path::new(r"C:\somewhere\target\release\rocker.exe");
        assert_eq!(home_for(built), Path::new(r"C:\somewhere\target\release"));
        assert_eq!(home_for(&his.join("Programs").join("Desk Control").join("Desk Control.exe")), his.join("Programs").join("Desk Control"));
    }

    #[test]
    fn a_test_is_never_a_copy_in_program_files() {
        assert!(!protected());
    }
}
