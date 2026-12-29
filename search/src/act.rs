//! What Enter does. A test uses a stand-in that only writes down what would have happened.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Registry::{HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::apps::{App, Com, Picture};
use crate::wide;

#[derive(Clone, Debug, PartialEq)]
pub enum Deed {
    /// An app, by the Start menu's name for it.
    App(String),
    /// Windows handles consent.
    Admin(String),
    /// A window that's already open.
    SwitchTo(isize),
    File(PathBuf),
    /// The folder it's in, with it chosen.
    ShowInFolder(PathBuf),
    /// One of Windows' or T3's own links.
    Link(String),
    /// Words for his browser to look up. This is the only thing that ever leaves, and only on Enter.
    Web(String),
    Copy(String),
}

pub use crate::apps::Windows;

/// Everything that reaches out to Windows, so a test can stand in for it.
pub trait Doer: Send + Sync {
    /// A stand-in can hold the first read on its own thread.
    fn before_names(&self) {}
    /// An empty error means he declined the Windows prompt.
    fn run(&self, deed: &Deed) -> Result<(), String>;
    /// Whether a window is still there to switch to.
    fn still_open(&self, window: isize) -> bool;
    /// The Start menu's list.
    fn apps(&self) -> Result<Vec<App>, String>;
    /// The front window of each app that's open, by the app's id.
    fn open_now(&self, apps: &[App]) -> HashMap<String, isize>;
    fn open_windows(&self, apps: &[App]) -> Windows {
        let apps = self.open_now(apps).into_iter().map(|(id, hwnd)| (id, (hwnd, 1))).collect();
        Windows { apps, titles: Vec::new() }
    }
    fn icon(&self, app: &str, px: u32) -> Option<Picture>;
    fn recent_files(&self, _app: &str) -> Result<Vec<PathBuf>, ()> { Ok(Vec::new()) }
    fn browser_name(&self) -> &'static str { "Your browser" }
    fn uses_foreground(&self) -> bool { false }
    fn power(&self, _action: crate::start::Power) -> Result<(), String> {
        Err("Power actions aren’t available in this session.".into())
    }
}

pub struct Real;

// A static power import loads its dependencies before the app can set its DLL policy.
// Resolve Sleep only when requested, restricting dependency lookup to System32.
fn sleep_windows() -> Result<(), String> {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    use windows::core::s;
    type Suspend = unsafe extern "system" fn(u8, u8, u8) -> u8;
    // SAFETY: The library and export names are fixed, terminated strings. The signature
    // uses the three BOOLEAN arguments and BOOLEAN result from powrprof.h. The function
    // pointer is used only while we own the library reference.
    unsafe {
        let library = LoadLibraryExW(w!("powrprof.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|e| said(&e))?;
        let slept = GetProcAddress(library, s!("SetSuspendState")).is_some_and(|entry| {
            let suspend = std::mem::transmute::<unsafe extern "system" fn() -> isize, Suspend>(entry);
            suspend(0, 0, 0) != 0
        });
        let _ = FreeLibrary(library);
        if slept { Ok(()) } else { Err("Windows couldn’t put the computer to sleep.".into()) }
    }
}

pub(crate) fn power(action: crate::start::Power) -> Result<(), String> {
    use crate::start::Power::*;
    match action {
        // Safety: the real UI routes this call only after the user picked a power action.
        Lock => unsafe { windows::Win32::System::Shutdown::LockWorkStation().map_err(|e| said(&e)) },
        Sleep => sleep_windows(),
        Restart | ShutDown => {
            use std::os::windows::process::CommandExt;
            let mut path = [0u16; 260];
            // Safety: Windows writes the system directory into this buffer, which owns all the bytes.
            let n = unsafe { windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut path)) } as usize;
            if n == 0 || n >= path.len() { return Err("Windows couldn’t give the system directory.".into()); }
            let folder = String::from_utf16_lossy(&path[..n]);
            let mode = if action == Restart { "/r" } else { "/s" };
            let status = std::process::Command::new(Path::new(&folder).join("shutdown.exe"))
                .args([mode, "/t", "0"]).creation_flags(0x0800_0000).status().map_err(|e| e.to_string())?;
            if status.success() { Ok(()) } else { Err(format!("Windows declined to {} ({status}).", action.name().to_lowercase())) }
        }
    }
}

/// The Start entry includes the shortcut's arguments. Several can share one exe.
pub(crate) fn app_target(id: &str) -> String {
    format!(r"shell:AppsFolder\{id}")
}

pub fn run(deed: &Deed) -> Result<(), String> {
    let _com = Com::new();
    match deed {
        Deed::App(id) => launch(&app_target(id)),
        Deed::Admin(target) => launch_as(target, true),
        Deed::SwitchTo(window) => switch_to(*window),
        Deed::File(path) => launch(&path.to_string_lossy()),
        Deed::ShowInFolder(path) => show(path),
        Deed::Link(link) => launch(link),
        Deed::Web(words) => search(words),
        Deed::Copy(text) => copy(text),
    }
}

pub fn still_open(window: isize) -> bool {
    unsafe { IsWindow(Some(HWND(window as *mut _))).as_bool() }
}

fn launch(what: &str) -> Result<(), String> {
    launch_as(what, false)
}

fn launch_as(what: &str, admin: bool) -> Result<(), String> {
    let file = wide(what);
    let go = |verb: PCWSTR| unsafe {
        let mut ask = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            // What went wrong is said in the window here, not in a box of Windows' own.
            fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
            lpVerb: verb,
            lpFile: PCWSTR(file.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut ask)
    };
    if admin {
        // No means stay in search without a message, a fallback launch, or a remembered pick.
        return go(w!("runas")).map_err(admin_error);
    }
    let result = match go(PCWSTR::null()) {
        // Nothing opens this kind of file yet, so ask which app should, as File Explorer does.
        Err(e) if e.code() == ERROR_NO_ASSOCIATION.to_hresult() => go(w!("openas")),
        other => other,
    };
    match result {
        // He said no to a question from Windows, which isn't a failure.
        Err(e) if e.code() != ERROR_CANCELLED.to_hresult() => Err(said(&e)),
        _ => Ok(()),
    }
}

fn admin_error(e: windows::core::Error) -> String {
    if e.code() == ERROR_CANCELLED.to_hresult() { String::new() } else { said(&e) }
}

/// Windows' own words, without the full stop.
fn said(e: &windows::core::Error) -> String {
    let text = e.message();
    let text = text.trim().trim_end_matches('.');
    if text.is_empty() { format!("Windows error {:#x}", e.code().0) } else { text.into() }
}

fn switch_to(window: isize) -> Result<(), String> {
    let w = HWND(window as *mut _);
    unsafe {
        if IsIconic(w).as_bool() {
            let _ = ShowWindowAsync(w, SW_RESTORE);
        }
        if SetForegroundWindow(w).as_bool() { Ok(()) } else { Err("Windows wouldn't bring it to the front".into()) }
    }
}

fn show(path: &Path) -> Result<(), String> {
    let name = wide(&path.to_string_lossy());
    unsafe {
        let mut id: *mut ITEMIDLIST = std::ptr::null_mut();
        SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut id, 0, None).map_err(|e| said(&e))?;
        let result = SHOpenFolderAndSelectItems(id, None, 0).map_err(|e| said(&e));
        CoTaskMemFree(Some(id as *const _));
        result
    }
}

fn registry(root: HKEY, key: &str, value: PCWSTR) -> Option<String> {
    let (key, mut text, mut size) = (wide(key), [0u16; 1024], 2048u32);
    let to = text.as_mut_ptr() as *mut _;
    let found = unsafe { RegGetValueW(root, PCWSTR(key.as_ptr()), value, RRF_RT_REG_SZ, None, Some(to), Some(&mut size)) };
    found.is_ok().then(|| String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]))
}

/// The program that opens web pages.
pub(crate) fn browser() -> Option<PathBuf> {
    let choice = r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice";
    let kind = registry(HKEY_CURRENT_USER, choice, w!("ProgId"))?;
    let command = registry(HKEY_CLASSES_ROOT, &format!(r"{kind}\shell\open\command"), PCWSTR::null())?;
    let exe = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => command.split(' ').next()?,
    };
    Some(exe.into())
}

fn is_firefox(exe: &Path) -> bool {
    exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("firefox.exe"))
}

/// What to call it on the row.
pub fn browser_name() -> &'static str {
    if browser().is_some_and(|b| is_firefox(&b)) { "Firefox" } else { "Your browser" }
}

fn search(words: &str) -> Result<(), String> {
    match browser() {
        // Firefox looks it up with whichever search engine he has set there.
        Some(exe) if is_firefox(&exe) => {
            let start = std::process::Command::new(exe).arg("-search").arg(words).spawn();
            start.map(drop).map_err(|e| e.to_string())
        }
        _ => launch(&format!("https://duckduckgo.com/?q={}", encoded(words))),
    }
}

fn encoded(words: &str) -> String {
    let safe = |b: u8| b.is_ascii_alphanumeric() || b"-._~".contains(&b);
    words.bytes().map(|b| if safe(b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn copy(text: &str) -> Result<(), String> {
    let text = wide(text);
    unsafe {
        // Another program may have the clipboard open for a moment.
        let mut opened = OpenClipboard(None);
        for _ in 0..10 {
            if opened.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
            opened = OpenClipboard(None);
        }
        opened.map_err(|_| "another program is using the clipboard")?;
        let result = put(&text).map_err(|e| said(&e));
        let _ = CloseClipboard();
        result
    }
}

unsafe fn put(text: &[u16]) -> windows::core::Result<()> {
    unsafe {
        EmptyClipboard()?;
        let block = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2)?;
        let to = GlobalLock(block) as *mut u16;
        if to.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(text.as_ptr(), to, text.len());
        let _ = GlobalUnlock(block);
        // The clipboard owns it from here.
        SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(block.0))).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declining_elevation_is_quiet_but_other_errors_are_reported() {
        assert!(admin_error(ERROR_CANCELLED.to_hresult().into()).is_empty());
        assert!(!admin_error(ERROR_ACCESS_DENIED.to_hresult().into()).is_empty());
    }

    #[test]
    fn words_for_a_web_address_are_safe() {
        assert_eq!(encoded("a b&c=ü"), "a%20b%26c%3D%C3%BC");
    }
}
