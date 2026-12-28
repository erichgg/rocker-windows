//! What File Explorer and the desktop say about themselves: whether the list of files has the keyboard, so a Space isn't
//! something he's typing, and which file is chosen in it. It only ever reads.

use std::path::PathBuf;

use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Interface, PCWSTR, w};

use crate::apps::taken;

pub fn class_of(window: HWND) -> String {
    let mut name = [0u16; 128];
    let n = unsafe { GetClassNameW(window, &mut name) } as usize;
    String::from_utf16_lossy(&name[..n])
}

/// A File Explorer window or the desktop. Asked each time another window comes to the front, so it's quick.
pub fn is_explorer(window: HWND) -> bool {
    match class_of(window).as_str() {
        "CabinetWClass" => true,
        "Progman" | "WorkerW" => unsafe { FindWindowExW(Some(window), None, w!("SHELLDLL_DefView"), None) }.is_ok(),
        _ => false,
    }
}

/// True only when the list of files itself has the keyboard. It says what has to be there, not what mustn't be, so a kind
/// of text box nobody thought of, a dialog, the folder tree, or a menu is a no.
///
/// Decision: QuickLook and Peek ask the opposite (is there a blinking cursor, or a box with "Edit" in its name?), and
/// each has had to add exceptions since, such as Windows 11's search box, which has neither.
pub fn list_has_keyboard(front: HWND) -> bool {
    if !is_explorer(front) {
        return false;
    }
    let mut now = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    let thread = unsafe { GetWindowThreadProcessId(front, None) };
    if thread == 0 || unsafe { GetGUIThreadInfo(thread, &mut now) }.is_err() {
        return false;
    }
    is_the_list(front, thread, &now)
}

/// See [`list_has_keyboard`]. By itself, so a test can say which of its own windows has the keyboard.
pub fn is_the_list(front: HWND, thread: u32, now: &GUITHREADINFO) -> bool {
    // A menu is open, a window is being dragged, or there's a cursor to type at.
    let busy = GUI_CARETBLINKING | GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE | GUI_INMOVESIZE;
    if now.flags.0 & busy.0 != 0 || !now.hwndCaret.is_invalid() || now.hwndFocus.is_invalid() {
        return false;
    }
    // The list is DirectUIHWND in a folder and SysListView32 on the desktop, and its parent is the folder's view. Explorer
    // draws other things with DirectUIHWND too, with other parents. A name being changed is a box of its own inside the
    // list, and then that box has the keyboard.
    let list = matches!(class_of(now.hwndFocus).as_str(), "DirectUIHWND" | "SysListView32");
    let parent = unsafe { GetAncestor(now.hwndFocus, GA_PARENT) };
    let inside = unsafe { IsChild(front, now.hwndFocus) }.as_bool();
    list && inside && class_of(parent) == "SHELLDLL_DefView" && !menu_open(thread)
}

/// Windows 11 draws its right-click menu in a window of its own and leaves the keyboard where it was.
fn menu_open(thread: u32) -> bool {
    unsafe extern "system" fn each(window: HWND, found: LPARAM) -> BOOL {
        let menu = unsafe { IsWindowVisible(window) }.as_bool()
            && matches!(class_of(window).as_str(), "#32768" | "Microsoft.UI.Content.PopupWindowSiteBridge" | "Xaml_WindowedPopupClass");
        if menu {
            unsafe { *(found.0 as *mut bool) = true };
        }
        (!menu).into()
    }
    let mut found = false;
    let _ = unsafe { EnumThreadWindows(thread, Some(each), LPARAM(&mut found as *mut bool as isize)) };
    found
}

/// The file or folder that's chosen in this window: the one with the keyboard when there are several. None when nothing
/// is, or when it's something with no place on the disk, such as the Recycle Bin. Needs COM, and waits for Explorer, so
/// never from a window's own thread.
pub fn chosen(front: HWND) -> Option<PathBuf> {
    chosen_in(&view_of(front)?)
}

/// The list of files in a window. File Explorer's tabs are windows of their own, and the one on top is the one he sees.
fn view_of(front: HWND) -> Option<IFolderView2> {
    unsafe {
        let all: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
        let browser = |of: &IDispatch| of.cast::<IServiceProvider>().ok()?.QueryService::<IShellBrowser>(&SID_STopLevelBrowser).ok();
        let view = |b: IShellBrowser| b.QueryActiveShellView().ok()?.cast::<IFolderView2>().ok();
        if class_of(front) != "CabinetWClass" {
            let (none, mut window) = (VARIANT::default(), 0);
            let desktop = all.FindWindowSW(&none, &none, SWC_DESKTOP, &mut window, SWFO_NEEDDISPATCH).ok()?;
            return view(browser(&desktop)?);
        }
        let tab = FindWindowExW(Some(front), None, w!("ShellTabWindowClass"), None).unwrap_or_default();
        (0..all.Count().ok()?).find_map(|i| {
            let b = browser(&all.Item(&VARIANT::from(i)).ok()?)?;
            let window = b.GetWindow().ok()?;
            (window == tab || (tab.is_invalid() && window == front)).then(|| view(b)).flatten()
        })
    }
}

/// See [`chosen`]. By itself, so a test can use a list of its own.
pub fn chosen_in(view: &IFolderView2) -> Option<PathBuf> {
    unsafe {
        if view.ItemCount(SVGIO_SELECTION).ok()? < 1 {
            return None;
        }
        let at = view.GetFocusedItem().ok().filter(|at| {
            let Ok(id) = view.Item(*at) else { return false };
            let how = view.GetSelectionState(id).unwrap_or(0);
            CoTaskMemFree(Some(id as *const _));
            how & SVSI_SELECT.0 as u32 != 0
        });
        let item: IShellItem = match at {
            Some(at) => view.GetItem(at).ok()?,
            None => view.Items::<IShellItemArray>(SVGIO_SELECTION).ok()?.GetItemAt(0).ok()?,
        };
        let path = taken(item.GetDisplayName(SIGDN_FILESYSPATH));
        (!path.is_empty()).then(|| path.into())
    }
}

/// PowerToys has its own Space, and two previews for one key would be worse than either.
pub fn powertoys_is_running() -> bool {
    program_is_running("PowerToys.exe")
}

pub fn program_is_running(name: &str) -> bool {
    unsafe {
        let Ok(all) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut one = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(all, &mut one).is_ok();
        let mut found = false;
        while more && !found {
            let end = one.szExeFile.iter().position(|c| *c == 0).unwrap_or(one.szExeFile.len());
            found = String::from_utf16_lossy(&one.szExeFile[..end]).eq_ignore_ascii_case(name);
            more = Process32NextW(all, &mut one).is_ok();
        }
        let _ = CloseHandle(all);
        found
    }
}

/// What Windows calls this kind of file, such as "Text Document".
pub fn kind_of(name: &str, folder: bool) -> String {
    let name = crate::wide(name);
    let mut about = SHFILEINFOW::default();
    let flags = windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(if folder { 0x10 } else { 0x80 });
    let how = SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES;
    unsafe { SHGetFileInfoW(PCWSTR(name.as_ptr()), flags, Some(&mut about), size_of::<SHFILEINFOW>() as u32, how) };
    let end = about.szTypeName.iter().position(|c| *c == 0).unwrap_or(about.szTypeName.len());
    String::from_utf16_lossy(&about.szTypeName[..end])
}
