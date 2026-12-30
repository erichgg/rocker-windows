//! His pinned apps. The first time, they're read from Windows' own taskbar, so the dock starts with what he already
//! has. After that they're the dock's own list, in a file, and Windows' are never read again or written at all.
//!
//! Reading Windows' list is PixelPerch's (`src/taskbar/pins.rs` at commit 0137615, MIT, Copyright (c) 2026 Rover1218):
//! `parse_favorites`, `apps_folder_entry`, `pin_entry`, `expand_known_folder`, and how a shortcut is asked for its
//! program and app ID. The notice is in dock/COPIED.md.

use std::path::Path;

use serde_json::{Value, json};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CLSIDFromString, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM_READ};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RegGetValueW};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellItem, IShellLinkW, KF_FLAG_DEFAULT, SHCreateItemFromIDList, SHGetKnownFolderPath, SHGetNameFromIDList, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY, ShellLink};
use windows::core::{GUID, HSTRING, Interface, PWSTR, w};

use super::group::Pin;

/// The shell's own place for File Explorer, which is what Windows' pin of it opens.
const FILE_EXPLORER: &str = "::{52205FD8-5DFB-447D-801A-D0B52F2E83E1}";
pub const EXPLORER_ID: &str = "Microsoft.Windows.Explorer";
/// The Applications folder, as the shell writes it, and as it's asked for.
const APPS_PARSING: &str = "::{4234D49B-0245-4DF3-B780-3893943456E1}\\";
pub const APPS: &str = "shell:AppsFolder\\";
const PKEY_APP_ID: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };

/// Windows keeps its taskbar pins as one value: `00`, a length in four bytes, and an item, again and again, until
/// `FF`. This stops at any other mark, and at a length that runs past the end.
pub fn parse_favorites(blob: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut i = 0;
    while blob.get(i) == Some(&0x00) {
        let Some(len) = blob.get(i + 1..i + 5) else { break };
        let len = u32::from_le_bytes([len[0], len[1], len[2], len[3]]) as usize;
        let start = i + 5;
        let Some(item) = start.checked_add(len).and_then(|end| blob.get(start..end)) else { break };
        out.push(item);
        i = start + len;
    }
    out
}

/// `shell:AppsFolder\ID` for something in the Applications folder, else `None`.
pub fn apps_folder_entry(parsing: &str) -> Option<String> {
    let head = parsing.get(..APPS_PARSING.len())?;
    let rest = &parsing[APPS_PARSING.len()..];
    (head.eq_ignore_ascii_case(APPS_PARSING) && !rest.is_empty()).then(|| format!("{APPS}{rest}"))
}

/// What opens a pinned item, from its name and its folder's. A Store app's pin names only its ID, so its folder is what
/// tells it from a path.
pub fn pin_entry(parsing: &str, parent: Option<&str>) -> String {
    if let Some(e) = apps_folder_entry(parsing) {
        return e;
    }
    let in_apps = parent.is_some_and(|p| p.trim_end_matches('\\').eq_ignore_ascii_case(APPS_PARSING.trim_end_matches('\\')));
    if in_apps && !parsing.is_empty() { format!("{APPS}{parsing}") } else { parsing.to_string() }
}

/// A leading `{folder's number}` swapped for that folder's path. Ordinary programs in the Applications folder are named
/// this way.
pub fn expand_known_folder(path: &str, resolve: impl Fn(&str) -> Option<String>) -> String {
    if path.starts_with('{')
        && let Some(end) = path.find('}')
        && let Some(dir) = resolve(&path[..=end])
    {
        return format!("{dir}{}", &path[end + 1..]);
    }
    path.to_string()
}

/// What a shortcut says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Link {
    pub exe: String,
    pub app_id: String,
    /// It names no program and opens File Explorer, as Windows' own pin of it does.
    pub explorer: bool,
}

/// One pin, from what the shell says about it. `link` reads a shortcut, and `folder` finds a known folder's path.
pub fn pin_from(name: &str, parsing: &str, parent: Option<&str>, link: impl Fn(&str) -> Option<Link>, folder: impl Fn(&str) -> Option<String>, windows: &str) -> Pin {
    let entry = pin_entry(parsing, parent);
    let explorer = || Pin { name: name.into(), app_id: EXPLORER_ID.into(), exe: format!("{windows}\\explorer.exe").to_lowercase(), open: entry.clone() };
    if let Some(id) = entry.get(APPS.len()..).filter(|_| entry.get(..APPS.len()).is_some_and(|h| h.eq_ignore_ascii_case(APPS))) {
        // An ordinary program is named by where it is, and its windows name no ID, so its program is what matches.
        return if id.starts_with('{') {
            Pin { name: name.into(), app_id: String::new(), exe: expand_known_folder(id, folder).to_lowercase(), open: entry.clone() }
        } else if id.eq_ignore_ascii_case(EXPLORER_ID) {
            explorer()
        } else {
            Pin { name: name.into(), app_id: id.into(), exe: String::new(), open: entry.clone() }
        };
    }
    if entry.to_lowercase().ends_with(".lnk") {
        return match link(&entry) {
            Some(l) if l.exe.is_empty() && l.explorer => explorer(),
            Some(l) => Pin { name: name.into(), app_id: l.app_id, exe: l.exe.to_lowercase(), open: entry },
            // A shortcut that can't be read still opens.
            None => Pin { name: name.into(), app_id: String::new(), exe: String::new(), open: entry },
        };
    }
    Pin { name: name.into(), app_id: String::new(), exe: entry.to_lowercase(), open: entry }
}

/// A string the shell made, read and given back.
///
/// # Safety
/// `p` must be a string the shell allocated for the caller, or null.
pub(crate) unsafe fn take(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // Safety: the caller's promise. It ends in a zero, and is freed with the shell's own call once read.
    let s = unsafe { p.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
    s.filter(|s| !s.is_empty())
}

fn known_folder(guid: &str) -> Option<String> {
    // Safety: turns text into a folder's number and asks the shell for that folder's path, which `take` frees.
    unsafe {
        let id = CLSIDFromString(&HSTRING::from(guid)).ok()?;
        take(SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None).ok()?)
    }
}

fn read_link(path: &str) -> Option<Link> {
    // Safety: the shell's own shortcut reader, loading one file read-only. Every call is checked, and the buffer is
    // the size it's told.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(path), STGM_READ).ok()?;
        let mut buf = [0u16; 1024];
        let exe = link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok().map(|_| String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])).unwrap_or_default();
        let app_id = link.cast::<IPropertyStore>().ok().and_then(|s| s.GetValue(&PKEY_APP_ID).ok()).map(|v| v.to_string()).unwrap_or_default();
        let explorer = exe.is_empty()
            && link.GetIDList().ok().filter(|p| !p.is_null()).is_some_and(|list| {
                let name = SHGetNameFromIDList(list, SIGDN_DESKTOPABSOLUTEPARSING).ok().and_then(|s| take(s));
                CoTaskMemFree(Some(list as *const _));
                name.is_some_and(|n| n.eq_ignore_ascii_case(FILE_EXPLORER))
            });
        Some(Link { exe, app_id, explorer })
    }
}

/// Windows' own value, only read.
fn read_favorites() -> Option<Vec<u8>> {
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Taskband");
    let mut len = 0u32;
    // Safety: reads one value of his own registry, first for its size and then into a buffer of that size.
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key, w!("Favorites"), RRF_RT_REG_BINARY, None, None, Some(&mut len)).ok().ok()?;
        let mut buf = vec![0u8; len as usize];
        RegGetValueW(HKEY_CURRENT_USER, key, w!("Favorites"), RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)).ok().ok()?;
        buf.truncate(len as usize);
        Some(buf)
    }
}

fn item(list: &[u8]) -> Option<Pin> {
    // A copy that's lined up for the shell and ends in zeros, so the list always ends.
    let mut buf = vec![0u16; list.len() / 2 + 2];
    // Safety: copies `list.len()` bytes into a buffer at least that long, then hands the shell a list it only reads.
    unsafe {
        std::ptr::copy_nonoverlapping(list.as_ptr(), buf.as_mut_ptr().cast::<u8>(), list.len());
        let item: IShellItem = SHCreateItemFromIDList(buf.as_ptr().cast::<ITEMIDLIST>()).ok()?;
        let parsing = take(item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING).ok()?)?;
        let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok().and_then(|n| take(n)).unwrap_or_default();
        let parent = item.GetParent().ok().and_then(|p| take(p.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING).ok()?));
        let windows = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        Some(pin_from(&name, &parsing, parent.as_deref(), read_link, known_folder, &windows))
    }
}

/// Windows' own taskbar pins, in its order. Needs COM on this thread.
pub fn from_windows() -> Vec<Pin> {
    read_favorites().map(|blob| parse_favorites(&blob).into_iter().filter_map(item).collect()).unwrap_or_default()
}

pub fn to_text(pins: &[Pin]) -> String {
    let all: Vec<Value> = pins.iter().map(|p| json!({ "name": p.name, "app_id": p.app_id, "exe": p.exe, "open": p.open })).collect();
    serde_json::to_string_pretty(&all).unwrap_or_else(|_| "[]".into())
}

/// `None` when the text isn't a list of pins, so a damaged file is never taken for "no pins".
pub fn from_text(text: &str) -> Option<Vec<Pin>> {
    let all: Value = serde_json::from_str(text).ok()?;
    let word = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    Some(all.as_array()?.iter().map(|v| Pin { name: word(v, "name"), app_id: word(v, "app_id"), exe: word(v, "exe"), open: word(v, "open") }).filter(|p| !p.open.is_empty()).collect())
}

pub fn for_window(name: &str, first: &super::list::Seen) -> Option<Pin> {
    let open = if first.app_id.is_empty() { first.exe.clone() } else { format!("{APPS}{}", first.app_id) };
    (!open.is_empty()).then(|| Pin { name: name.into(), app_id: first.app_id.clone(), exe: first.exe.clone(), open })
}

/// Both Quick and the dock can change the order. Serialize writers and refuse to replace a list that changed under a tap.
pub fn save(folder: &Path, before: &[Pin], next: &[Pin]) -> std::io::Result<()> {
    use std::{fs, io::{Error, ErrorKind, Write}};
    fs::create_dir_all(folder)?;
    let lock = fs::File::options().create(true).truncate(false).write(true).open(folder.join("dock-pins.lock"))?;
    lock.try_lock().map_err(Error::from)?;
    let file = folder.join("dock-pins.json");
    match fs::read_to_string(&file) {
        Ok(text) if from_text(&text).as_deref() == Some(before) => {}
        Ok(_) => return Err(Error::other("Taskbar pins changed or could not be read")),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let temp = folder.join(format!("dock-pins.json.{}.tmp", std::process::id()));
    let mut out = fs::File::create_new(&temp)?;
    let result = out.write_all(to_text(next).as_bytes()).and_then(|_| out.sync_all());
    drop(out);
    let result = result.and_then(|_| fs::rename(&temp, file));
    if result.is_err() { let _ = fs::remove_file(temp); }
    result
}

/// The dock's pins: its own file if there is one, and otherwise Windows' pins, written to that file so they're read
/// from Windows only this once. With no folder they're read from Windows and kept nowhere.
pub fn load(folder: Option<&Path>, windows: impl FnOnce() -> Vec<Pin>) -> Vec<Pin> {
    let Some(folder) = folder else { return windows() };
    let file = folder.join("dock-pins.json");
    if let Some(pins) = std::fs::read_to_string(&file).ok().and_then(|text| from_text(&text)) {
        return pins;
    }
    let pins = windows();
    // A file that exists but can't be read is left alone, so nothing of his is overwritten.
    if !file.exists() && save(folder, &pins, &pins).is_err()
        && let Some(other) = std::fs::read_to_string(&file).ok().and_then(|text| from_text(&text))
    {
        return other;
    }
    pins
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOWS: &str = "C:\\Windows";

    fn no_link(_: &str) -> Option<Link> {
        None
    }

    fn no_folder(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn windows_value_splits_into_items_and_stops_at_the_end_mark() {
        let blob = [0u8, 2, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0xFF, 0, 9];
        assert_eq!(parse_favorites(&blob), vec![&[0u8, 0][..], &[1u8, 0, 0][..]]);
    }

    #[test]
    fn a_cut_short_value_is_read_safely() {
        assert!(parse_favorites(&[0, 200, 0, 0, 0, 1, 2]).is_empty());
        assert!(parse_favorites(&[]).is_empty());
        assert!(parse_favorites(&[0, 1]).is_empty());
        assert!(parse_favorites(&[0, 0xFF, 0xFF, 0xFF, 0xFF, 1]).is_empty(), "a length that would run off the end of memory");
        // A mark that isn't 00 ends the list too.
        assert_eq!(parse_favorites(&[0, 1, 0, 0, 0, 7, 5, 1, 0, 0, 0, 8]), vec![&[7u8][..]]);
    }

    #[test]
    fn a_store_app_is_pinned_by_its_id() {
        let apps = Some("::{4234D49B-0245-4DF3-B780-3893943456E1}");
        let pin = pin_from("Made Notes", "Made.Notes_abc123!App", apps, no_link, no_folder, WINDOWS);
        assert_eq!(pin, Pin { name: "Made Notes".into(), app_id: "Made.Notes_abc123!App".into(), exe: String::new(), open: "shell:AppsFolder\\Made.Notes_abc123!App".into() });
        let same = pin_from("Made Notes", "::{4234d49b-0245-4df3-b780-3893943456e1}\\Made.Notes_abc123!App", None, no_link, no_folder, WINDOWS);
        assert_eq!(same, pin);
    }

    #[test]
    fn an_ordinary_program_in_the_apps_folder_is_matched_by_where_it_is() {
        let folder = |g: &str| (g == "{6D809377-6AF0-444B-8957-A3773F02200E}").then(|| "C:\\Program Files".to_string());
        let apps = Some("::{4234D49B-0245-4DF3-B780-3893943456E1}");
        let pin = pin_from("Made Games", "{6D809377-6AF0-444B-8957-A3773F02200E}\\Made\\games.exe", apps, no_link, folder, WINDOWS);
        assert_eq!((pin.app_id.as_str(), pin.exe.as_str()), ("", "c:\\program files\\made\\games.exe"));
        assert!(pin.open.starts_with("shell:AppsFolder\\{6D80"), "and it's opened the way Windows names it");
        // A folder nobody knows is left as it was.
        assert_eq!(expand_known_folder("{00000000-0000-0000-0000-000000000000}\\a.exe", no_folder), "{00000000-0000-0000-0000-000000000000}\\a.exe");
        assert_eq!(expand_known_folder("D:\\a.exe", folder), "D:\\a.exe");
    }

    #[test]
    fn a_shortcut_is_asked_for_its_program_and_its_id() {
        let link = |path: &str| path.ends_with("Chatter.lnk").then(|| Link { exe: "C:\\Made\\Chatter\\Update.exe".into(), app_id: "Made.Chatter".into(), explorer: false });
        let pin = pin_from("Chatter", "C:\\Pins\\Chatter.lnk", Some("C:\\Pins"), link, no_folder, WINDOWS);
        assert_eq!(pin, Pin { name: "Chatter".into(), app_id: "Made.Chatter".into(), exe: "c:\\made\\chatter\\update.exe".into(), open: "C:\\Pins\\Chatter.lnk".into() });
        // One that can't be read still opens, and simply matches no window.
        let broken = pin_from("Broken", "C:\\Pins\\Broken.lnk", None, no_link, no_folder, WINDOWS);
        assert_eq!((broken.exe.as_str(), broken.open.as_str()), ("", "C:\\Pins\\Broken.lnk"));
    }

    #[test]
    fn windows_own_pin_of_file_explorer_is_explorers() {
        let link = |_: &str| Some(Link { exe: String::new(), app_id: String::new(), explorer: true });
        let pin = pin_from("File Explorer", "C:\\Pins\\File Explorer.lnk", None, link, no_folder, WINDOWS);
        assert_eq!((pin.app_id.as_str(), pin.exe.as_str()), (EXPLORER_ID, "c:\\windows\\explorer.exe"));
        let by_id = pin_from("File Explorer", "Microsoft.Windows.Explorer", Some("::{4234D49B-0245-4DF3-B780-3893943456E1}"), no_link, no_folder, WINDOWS);
        assert_eq!((by_id.app_id.as_str(), by_id.exe.as_str()), (EXPLORER_ID, "c:\\windows\\explorer.exe"));
    }

    #[test]
    fn a_bare_program_is_pinned_by_its_path() {
        let pin = pin_from("Paint", "C:\\Made\\Paint.exe", Some("C:\\Made"), no_link, no_folder, WINDOWS);
        assert_eq!((pin.exe.as_str(), pin.open.as_str()), ("c:\\made\\paint.exe", "C:\\Made\\Paint.exe"));
    }

    #[test]
    fn the_file_keeps_every_pin_and_a_damaged_one_isnt_taken_for_none() {
        let pins = vec![
            Pin { name: "Made Notes".into(), app_id: "Made.Notes!App".into(), exe: String::new(), open: "shell:AppsFolder\\Made.Notes!App".into() },
            Pin { name: "Paint \"2\"".into(), app_id: String::new(), exe: "c:\\made\\paint.exe".into(), open: "C:\\Made\\Paint.exe".into() },
        ];
        assert_eq!(from_text(&to_text(&pins)), Some(pins));
        assert_eq!(from_text("[]"), Some(Vec::new()), "no pins is a real answer");
        assert_eq!(from_text("{\"half\": "), None);
        assert_eq!(from_text("\"pins\""), None);
    }

    #[test]
    fn windows_pins_are_read_once_and_then_the_docks_own_file_is_used() {
        let folder = std::env::temp_dir().join(format!("rocker-dock-pins-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let made = || vec![Pin { name: "Paint".into(), app_id: String::new(), exe: "c:\\made\\paint.exe".into(), open: "C:\\Made\\Paint.exe".into() }];
        assert_eq!(load(Some(&folder), made), made());
        // The second time Windows isn't asked at all.
        assert_eq!(load(Some(&folder), || panic!("Windows' pins were read a second time")), made());
        // A damaged file is left as it is, and Windows' pins are used for now.
        std::fs::write(folder.join("dock-pins.json"), "{half").unwrap();
        assert_eq!(load(Some(&folder), made), made());
        assert_eq!(std::fs::read_to_string(folder.join("dock-pins.json")).unwrap(), "{half");
        // With nowhere to keep them, they're read each time and nothing is written.
        assert_eq!(load(None, made), made());
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A look at this PC's own pins. Run it by name with `--ignored`. It prints how many there are and never what.
    #[test]
    #[ignore]
    fn this_pcs_pins_can_be_read() {
        let _com = super::super::apps::Com::new();
        let blob = read_favorites().unwrap_or_default();
        let (items, pins) = (parse_favorites(&blob).len(), from_windows());
        println!("{items} items in Windows' value, {} read as pins, {} with an app ID, {} with a program", pins.len(), pins.iter().filter(|p| !p.app_id.is_empty()).count(), pins.iter().filter(|p| !p.exe.is_empty()).count());
        assert_eq!(items, pins.len());
        assert!(pins.iter().all(|p| !p.open.is_empty()));
    }
}
