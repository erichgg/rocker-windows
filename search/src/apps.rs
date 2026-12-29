//! Apps, from the Start menu's own list, their pictures, and which of them are open now.

use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::Common::IObjectArray;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, GUID, Interface, PCWSTR, PWSTR};

use crate::wide;

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub name: String,
    /// Windows' own name for it. `shell:AppsFolder\` and this opens it.
    pub id: String,
    /// The program it starts, when it's an ordinary one.
    pub exe: String,
}

/// COM on this thread for as long as this lives.
pub struct Com(bool);

impl Com {
    pub fn new() -> Com {
        Com(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Text that Windows made for us to give back.
pub(crate) unsafe fn taken(text: windows::core::Result<PWSTR>) -> String {
    let Ok(p) = text else { return String::new() };
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

/// Everything in the Start menu. Needs COM.
pub fn list() -> windows::core::Result<Vec<App>> {
    let mut out = Vec::new();
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let all: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let (mut next, mut got) = ([None], 0);
            if all.Next(&mut next, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            let Some(item) = next[0].take() else { break };
            let name = taken(item.GetDisplayName(SIGDN_NORMALDISPLAY));
            let id = taken(item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING));
            let target = |i: IShellItem2| taken(i.GetString(&PKEY_Link_TargetParsingPath));
            let exe = item.cast::<IShellItem2>().map(target).unwrap_or_default();
            // Web links and help files that installers leave in the Start menu aren't apps.
            let not_app = id.contains("://") || [".chm", ".url", ".txt", ".html", ".htm", ".pdf"].iter().any(|e| exe.to_lowercase().ends_with(e));
            if !name.is_empty() && !id.is_empty() && !not_app {
                out.push(App { name, id, exe });
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
    Ok(out)
}

/// `PKEY_Link_TargetParsingPath`, which the windows crate leaves out.
#[allow(non_upper_case_globals)]
const PKEY_Link_TargetParsingPath: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25), pid: 2 };

pub fn load(file: &Path) -> Vec<App> {
    let read = fs::read(file).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let text = |v: &Value, i: usize| v.get(i).and_then(Value::as_str).map(str::to_owned);
    let all = read.as_ref().and_then(Value::as_array).into_iter().flatten();
    all.filter_map(|v| Some(App { name: text(v, 0)?, id: text(v, 1)?, exe: text(v, 2)? })).collect()
}

pub fn save(file: &Path, apps: &[App]) -> std::io::Result<()> {
    let all: Vec<Value> = apps.iter().map(|a| json!([a.name, a.id, a.exe])).collect();
    let part = file.with_extension("part");
    fs::write(&part, Value::Array(all).to_string())?;
    fs::rename(&part, file)
}

/// A picture, four bytes a pixel, already multiplied by its alpha.
#[derive(Clone)]
pub struct Picture {
    pub wide: u32,
    pub tall: u32,
    pub pixels: Vec<u8>,
}

/// The shell's picture of something: an app's icon, or what's in a picture or film. Needs COM.
pub fn picture(shell_name: &str, wide_px: i32, tall_px: i32, how: SIIGBF) -> windows::core::Result<Picture> {
    let name = wide(shell_name);
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)?;
        let bitmap = item.GetImage(SIZE { cx: wide_px, cy: tall_px }, how)?;
        let result = pixels(bitmap);
        let _ = DeleteObject(bitmap.into());
        result.ok_or_else(|| windows::core::Error::from(E_FAIL))
    }
}

/// Ask Windows for the icon associated with an extension without opening a file.
pub fn type_picture(extension: &str) -> Option<Picture> {
    let extension = wide(extension);
    let mut shell = SHFILEINFOW::default();
    // Safety: the shell gets a terminated extension and writes only to our SHFILEINFO. Each returned handle is released.
    unsafe {
        let got = SHGetFileInfoW(PCWSTR(extension.as_ptr()), FILE_ATTRIBUTE_NORMAL, Some(&mut shell),
            size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_USEFILEATTRIBUTES);
        if got == 0 || shell.hIcon.is_invalid() { return None; }
        let mut info = ICONINFO::default();
        let picture = if GetIconInfo(shell.hIcon, &mut info).is_ok() {
            let image = if info.hbmColor.is_invalid() { None } else { pixels(info.hbmColor) };
            if !info.hbmColor.is_invalid() { let _ = DeleteObject(info.hbmColor.into()); }
            if !info.hbmMask.is_invalid() { let _ = DeleteObject(info.hbmMask.into()); }
            image
        } else { None };
        let _ = DestroyIcon(shell.hIcon);
        picture
    }
}

unsafe fn pixels(bitmap: HBITMAP) -> Option<Picture> {
    unsafe {
        let mut b = BITMAP::default();
        if GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as *mut c_void)) == 0 {
            return None;
        }
        let (w, h) = (b.bmWidth, b.bmHeight.abs());
        if w <= 0 || h <= 0 || w > 8192 || h > 8192 {
            return None;
        }
        let mut head = BITMAPINFO::default();
        head.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, bitmap, 0, h as u32, Some(px.as_mut_ptr() as *mut c_void), &mut head, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if lines != h {
            return None;
        }
        multiplied(&mut px);
        Some(Picture { wide: w as u32, tall: h as u32, pixels: px })
    }
}

/// From Windows' order, blue first, to ours, with each colour multiplied by how solid it is.
///
/// Windows gives most pictures that way already, but not every app's icon. A colour stronger than its own solidness gives
/// those away, and drawn as they come they get a speckled edge. A picture with no alpha at all is a solid one.
fn multiplied(px: &mut [u8]) {
    let solid = px.chunks_exact(4).all(|p| p[3] == 0);
    let plain = !solid && px.chunks_exact(4).any(|p| p[..3].iter().any(|c| *c > p[3]));
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
        if solid {
            p[3] = 255;
        } else if plain {
            let a = p[3] as u16;
            p[..3].iter_mut().for_each(|c| *c = (*c as u16 * a / 255) as u8);
        }
    }
}

/// An open window, in front-to-back order.
pub struct Open {
    pub window: isize,
    pub title: String,
    app_id: String,
    exe: String,
    explorer: bool,
}

/// Every window he could switch to.
pub fn open_now() -> Vec<Open> {
    unsafe extern "system" fn each(w: HWND, to: LPARAM) -> BOOL {
        let all = unsafe { &mut *(to.0 as *mut Vec<HWND>) };
        all.push(w);
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    let mut known: HashMap<u32, (String, String)> = HashMap::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
        let ours = GetCurrentProcessId();
        all.into_iter().filter_map(|w| {
            let style = GetWindowLongW(w, GWL_EXSTYLE) as u32;
            let hidden = !IsWindowVisible(w).as_bool() || (style & WS_EX_TOOLWINDOW.0 != 0 && style & WS_EX_APPWINDOW.0 == 0);
            let owned = GetWindow(w, GW_OWNER).is_ok_and(|o| !o.is_invalid()) && style & WS_EX_APPWINDOW.0 == 0;
            if hidden || owned {
                return None;
            }
            // Windows keeps some app windows ready but hidden.
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(w, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut c_void, 4);
            let mut pid = 0;
            GetWindowThreadProcessId(w, Some(&mut pid));
            if cloaked != 0 || pid == ours {
                return None;
            }
            let length = GetWindowTextLengthW(w);
            if length <= 0 { return None; }
            let mut text = vec![0; (length as usize + 1).min(32768)];
            let copied = GetWindowTextW(w, &mut text);
            if copied == 0 { return None; }
            let title = String::from_utf16_lossy(&text[..copied as usize]);
            let (exe, package) = known.entry(pid).or_insert_with(|| process(pid)).clone();
            let own = window_id(w);
            let mut class = [0u16; 32];
            let n = GetClassNameW(w, &mut class) as usize;
            let explorer = exe.ends_with(r"\explorer.exe");
            if explorer && String::from_utf16_lossy(&class[..n]) != "CabinetWClass" {
                return None;
            }
            Some(Open { window: w.0 as isize, title, app_id: if own.is_empty() { package } else { own }, exe, explorer })
        }).collect()
    }
}

fn window_id(w: HWND) -> String {
    unsafe {
        let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(w) else { return String::new() };
        store.GetValue(&PKEY_AppUserModel_ID).map(|v| v.to_string()).unwrap_or_default()
    }
}

/// A program's path, in small letters, and its Store name if it has one.
fn process(pid: u32) -> (String, String) {
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return Default::default() };
        let mut path = [0u16; 1024];
        let mut n = path.len() as u32;
        let found = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut n).is_ok();
        let exe = if found { String::from_utf16_lossy(&path[..n as usize]).to_lowercase() } else { String::new() };
        let mut id = [0u16; 200];
        let mut n = id.len() as u32;
        let package = GetApplicationUserModelId(p, &mut n, Some(PWSTR(id.as_mut_ptr()))) == ERROR_SUCCESS;
        let _ = CloseHandle(p);
        (exe, if package { String::from_utf16_lossy(&id[..n.saturating_sub(1) as usize]) } else { String::new() })
    }
}

/// Two views of the same enumeration. Titles never go in the saved app list.
pub struct Windows {
    pub apps: HashMap<String, (isize, u32)>,
    pub titles: Vec<(isize, String)>,
}

/// Keep every caption, including windows without a Start menu entry.
pub fn window_list(apps: &[App], open: Vec<Open>) -> Windows {
    let apps = match_windows(apps, &open);
    let titles = open.into_iter().map(|w| (w.window, w.title)).collect();
    Windows { apps, titles }
}

/// The front window of each app that has one, by the app's id.
pub fn match_up(apps: &[App], open: &[Open]) -> HashMap<String, isize> {
    match_windows(apps, open).into_iter().map(|(app, (window, _))| (app, window)).collect()
}

pub fn match_windows(apps: &[App], open: &[Open]) -> HashMap<String, (isize, u32)> {
    let mut sharing: HashMap<String, usize> = HashMap::new();
    for a in apps.iter().filter(|a| !a.exe.is_empty()) {
        *sharing.entry(a.exe.to_lowercase()).or_default() += 1;
    }
    let mut out = HashMap::new();
    for a in apps {
        let exe = a.exe.to_lowercase();
        // Several entries can start one program in different ways, and then the program doesn't say which it was.
        let alone = !exe.is_empty() && sharing[&exe] == 1;
        let is_explorer = a.id == "Microsoft.Windows.Explorer";
        let fits = |o: &&Open| o.app_id.eq_ignore_ascii_case(&a.id) || (alone && !o.explorer && o.exe == exe) || (is_explorer && o.explorer);
        let mut matches = open.iter().filter(fits);
        if let Some(o) = matches.next() {
            out.insert(a.id.clone(), (o.window, matches.count() as u32 + 1));
        }
    }
    out
}

/// Read up to three file destinations from an app's Windows Recent list. No shortcut or app is run.
pub fn recent_files(app: &str) -> Result<Vec<std::path::PathBuf>, ()> {
    let read = || -> windows::core::Result<_> {
        // Safety: runs on the COM worker. The shell owns each object until its reference is released.
        unsafe {
            let lists: IApplicationDocumentLists = CoCreateInstance(&ApplicationDocumentLists, None, CLSCTX_INPROC_SERVER)?;
            let app = wide(app);
            lists.SetAppID(PCWSTR(app.as_ptr()))?;
            let items: IObjectArray = lists.GetList(ADLT_RECENT, 8)?;
            let mut files = Vec::new();
            for i in 0..items.GetCount()?.min(8) {
                let Ok(item) = items.GetAt::<IShellItem>(i) else { continue };
                let Ok(text) = item.GetDisplayName(SIGDN_FILESYSPATH) else { continue };
                let path = text.to_string().ok().map(std::path::PathBuf::from);
                CoTaskMemFree(Some(text.0.cast()));
                if let Some(path) = path.filter(|p| p.is_absolute() && p.file_name().is_some())
                    && !files.contains(&path)
                {
                    files.push(path);
                    if files.len() == 3 { break; }
                }
            }
            Ok(files)
        }
    };
    read().map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, exe: &str) -> App {
        App { name: name.into(), id: format!("Made.{name}"), exe: exe.into() }
    }

    fn open(window: isize, id: &str, exe: &str) -> Open {
        Open { window, title: format!("Window {window}"), app_id: id.into(), exe: exe.into(), explorer: exe.ends_with("explorer.exe") }
    }

    #[test]
    fn the_app_keeps_its_front_window_and_all_titles_are_searchable() {
        let apps = [app("Paint", r"C:\Made\Paint.exe")];
        let open = vec![open(1, "", r"c:\made\paint.exe"), open(2, "", r"c:\made\paint.exe"), open(3, "", "")];
        let seen = window_list(&apps, open);
        assert_eq!(seen.apps["Made.Paint"], (1, 2));
        assert_eq!(seen.titles, [(1, "Window 1".into()), (2, "Window 2".into()), (3, "Window 3".into())]);
    }

    #[test]
    fn the_right_window_belongs_to_the_right_app() {
        let apps = [app("Paint", r"C:\Made\Paint.exe"), app("Shell", r"C:\Made\sh.exe"), app("Shell as admin", r"C:\Made\sh.exe"), app("Store", "")];
        let open = [open(1, "", r"c:\made\sh.exe"), open(2, "", r"c:\made\paint.exe"), open(3, "", r"c:\made\paint.exe"), open(4, "made.store", "")];
        let m = match_up(&apps, &open);
        assert_eq!(m.get("Made.Paint"), Some(&2), "the one in front");
        assert_eq!(m.get("Made.Shell"), None, "two entries share it, so it could be either");
        assert_eq!(m.get("Made.Store"), Some(&4));
    }

    #[test]
    fn an_icon_that_comes_unmultiplied_is_multiplied_once() {
        // Blue first. A half-solid orange as some apps hand it over, then the same one as Windows usually gives it.
        let mut plain = [0, 128, 255, 128, 10, 20, 30, 255];
        multiplied(&mut plain);
        assert_eq!(plain, [128, 64, 0, 128, 30, 20, 10, 255]);
        let mut ready = [0, 64, 128, 128, 10, 20, 30, 255];
        multiplied(&mut ready);
        assert_eq!(ready, [128, 64, 0, 128, 30, 20, 10, 255]);
        let mut solid = [1, 2, 3, 0, 4, 5, 6, 0];
        multiplied(&mut solid);
        assert_eq!(solid, [3, 2, 1, 255, 6, 5, 4, 255]);
    }

    #[test]
    fn the_saved_list_is_the_same() {
        let file = std::env::temp_dir().join(format!("desk-search-apps-{}.json", std::process::id()));
        let apps = vec![app("Paint", r"C:\Made\Paint.exe"), app("Ünïcode 🎨", "")];
        save(&file, &apps).unwrap();
        assert_eq!(load(&file), apps);
        fs::write(&file, "{").unwrap();
        assert!(load(&file).is_empty());
        fs::remove_file(&file).unwrap();
        assert!(load(&file).is_empty());
    }
}
