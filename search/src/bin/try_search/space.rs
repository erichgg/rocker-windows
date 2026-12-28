//! Space on a file, against the list of files File Explorer itself uses (Windows' ExplorerBrowser), in a window of our
//! own on a desktop nobody can see. Real names being changed, real menus, and Explorer's own jump to a name.
//!
//! Two things are stand-ins. Each key is posted to the box it's meant for and told to the preview, and the test says which
//! of its own windows has the keyboard, so it never moves the keyboard or brings a window forward.

use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use desk_search::peek::{self, OPENED, Peek, Sees, Watch};
use desk_search::{explorer, stage};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::real::{processor, until};

type Job = Box<dyn FnOnce(&Hosted) + Send>;

static JOBS: Mutex<VecDeque<Job>> = Mutex::new(VecDeque::new());
const JOB: u32 = WM_APP + 9;
/// Where the jobs go, and which window the test says has the keyboard.
static EAR: AtomicIsize = AtomicIsize::new(0);
static KEYBOARD: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static HOSTED: std::cell::RefCell<Option<Hosted>> = const { std::cell::RefCell::new(None) };
}

/// What's on the thread that has the list.
struct Hosted {
    folder: HWND,
    browser: IExplorerBrowser,
    address: HWND,
    tree: HWND,
    /// A kind of box it has never heard of.
    other: HWND,
    /// A dialog with the same list in it, and a made-up desktop.
    dialog: HWND,
    dialog_browser: IExplorerBrowser,
    desktop: HWND,
    icons: HWND,
}

impl Hosted {
    fn view(&self) -> IFolderView2 {
        unsafe { self.browser.GetCurrentView().unwrap() }
    }
}

/// The window that has the keyboard when the list does.
fn list(browser: &IExplorerBrowser) -> HWND {
    unsafe {
        let view: IShellView = browser.GetCurrentView().unwrap();
        FindWindowExW(Some(view.GetWindow().unwrap()), None, w!("DirectUIHWND"), None).unwrap()
    }
}

fn hwnd(window: isize) -> HWND {
    HWND(window as *mut _)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

unsafe extern "system" fn plain(window: HWND, message: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(window, message, a, b) }
}

fn window(class: PCWSTR, parent: Option<HWND>, at: [i32; 4], style: u32) -> HWND {
    let kind = if parent.is_some() { WS_CHILD.0 } else { WS_OVERLAPPEDWINDOW.0 };
    let style = WINDOW_STYLE(style | WS_VISIBLE.0 | kind);
    unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), class, None, style, at[0], at[1], at[2], at[3], parent, None, None, None).unwrap() }
}

fn browse(parent: HWND, folder: &Path) -> IExplorerBrowser {
    unsafe {
        let b: IExplorerBrowser = CoCreateInstance(&ExplorerBrowser, None, CLSCTX_INPROC_SERVER).unwrap();
        let how = FOLDERSETTINGS { ViewMode: FVM_DETAILS.0 as u32, fFlags: 0 };
        b.Initialize(parent, &RECT { left: 0, top: 40, right: 800, bottom: 600 }, Some(&how)).unwrap();
        // Nothing about this folder is written down anywhere.
        b.SetOptions(EBO_NOPERSISTVIEWSTATE | EBO_NOTRAVELLOG).unwrap();
        let name = wide(&folder.to_string_lossy());
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None).unwrap();
        b.BrowseToObject(&item, 0).unwrap();
        b
    }
}

/// The thread with the list on it. Returns once everything's there.
fn host(folder: PathBuf) {
    let (say, hear) = channel();
    std::thread::spawn(move || unsafe {
        windows::Win32::System::Ole::OleInitialize(None).unwrap();
        InitCommonControls();
        for class in [w!("CabinetWClass"), w!("Progman"), w!("SHELLDLL_DefView"), w!("MadeUpTextBox")] {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(plain), lpszClassName: class, ..Default::default() });
        }
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(on_job), lpszClassName: w!("TryJobs"), ..Default::default() });
        let top = window(w!("CabinetWClass"), None, [100, 100, 820, 640], 0);
        let dialog = window(w!("#32770"), None, [100, 100, 820, 640], 0);
        let desktop = window(w!("Progman"), None, [0, 0, 800, 600], 0);
        let view = window(w!("SHELLDLL_DefView"), Some(desktop), [0, 0, 800, 600], 0);
        let hosted = Hosted {
            folder: top,
            browser: browse(top, &folder),
            address: window(w!("Edit"), Some(top), [0, 0, 400, 30], 0),
            tree: window(w!("SysTreeView32"), Some(top), [400, 0, 100, 30], 0),
            other: window(w!("MadeUpTextBox"), Some(top), [500, 0, 100, 30], 0),
            dialog,
            dialog_browser: browse(dialog, &folder),
            desktop,
            icons: window(w!("SysListView32"), Some(view), [0, 0, 800, 600], 0),
        };
        HOSTED.with(|h| *h.borrow_mut() = Some(hosted));
        let none = WINDOW_EX_STYLE(0);
        let ear = CreateWindowExW(none, w!("TryJobs"), None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).unwrap();
        let _ = say.send(ear.0 as isize);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            // No TranslateMessage: the letters are posted as letters already.
            DispatchMessageW(&m);
        }
    });
    EAR.store(hear.recv_timeout(Duration::from_secs(20)).expect("the list of files"), Relaxed);
}

unsafe extern "system" fn on_job(window: HWND, message: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    if message != JOB {
        return unsafe { DefWindowProcW(window, message, a, b) };
    }
    let job = JOBS.lock().unwrap().pop_front();
    if let Some(job) = job {
        HOSTED.with(|h| job(h.borrow().as_ref().unwrap()));
    }
    LRESULT(0)
}

/// Do this on the list's thread, without waiting.
fn send(job: impl FnOnce(&Hosted) + Send + 'static) {
    JOBS.lock().unwrap().push_back(Box::new(job));
    unsafe { PostMessageW(Some(hwnd(EAR.load(Relaxed))), JOB, WPARAM(0), LPARAM(0)).unwrap() };
}

fn on<T: Send + 'static>(job: impl FnOnce(&Hosted) -> T + Send + 'static) -> T {
    let (say, hear) = channel();
    send(move |h| drop(say.send(job(h))));
    hear.recv_timeout(Duration::from_secs(10)).expect("the list answers")
}

/// Explorer's list for real, and stand-ins for what a hidden desktop hasn't got.
#[derive(Default)]
struct Made {
    front: AtomicIsize,
    held: AtomicBool,
    powertoys: AtomicBool,
    listening: AtomicBool,
    asked: AtomicUsize,
    slow: AtomicBool,
}

impl Sees for Made {
    fn front(&self) -> isize {
        self.front.load(Relaxed)
    }
    fn list_has_keyboard(&self, window: isize) -> bool {
        let front = hwnd(window);
        let mut now = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let thread = unsafe { GetWindowThreadProcessId(front, None) };
        if !explorer::is_explorer(front) || unsafe { GetGUIThreadInfo(thread, &mut now) }.is_err() {
            return false;
        }
        now.hwndFocus = hwnd(KEYBOARD.load(Relaxed));
        explorer::is_the_list(front, thread, &now)
    }
    fn modifier_down(&self) -> bool {
        self.held.load(Relaxed)
    }
    fn chosen(&self, _: isize) -> Option<PathBuf> {
        self.asked.fetch_add(1, Relaxed);
        if self.slow.load(Relaxed) {
            sleep(Duration::from_millis(300));
        }
        on(|h| explorer::chosen_in(&h.view()))
    }
    fn powertoys(&self) -> bool {
        self.powertoys.load(Relaxed)
    }
    fn listen(&self, to: Option<isize>) -> Result<(), String> {
        self.listening.store(to.is_some(), Relaxed);
        // As the real one does, but only for keys pressed while this window is in front, and it never is. So nothing he
        // types is heard, and the test can still see whether Windows goes on telling the right window.
        let flags = if to.is_some() { RAWINPUTDEVICE_FLAGS(0) } else { RIDEV_REMOVE };
        let keyboard = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: flags, hwndTarget: hwnd(to.unwrap_or(0)) };
        unsafe { RegisterRawInputDevices(&[keyboard], size_of::<RAWINPUTDEVICE>() as u32) }.map_err(|e| e.message())
    }
}

fn watch<T: Send + 'static>(job: impl FnOnce(&mut Watch) -> T + Send + 'static) -> Option<T> {
    let (say, hear) = channel();
    stage::run(move || peek::with(|w| drop(say.send(job(w))))).unwrap();
    hear.recv_timeout(Duration::from_secs(5)).ok()
}

/// The window Windows tells about keys, out of the whole program.
fn told() -> Option<isize> {
    let (mut n, each) = (16, size_of::<RAWINPUTDEVICE>() as u32);
    let mut all = [RAWINPUTDEVICE::default(); 16];
    let got = unsafe { GetRegisteredRawInputDevices(Some(all.as_mut_ptr()), &mut n, each) };
    all[..(got as usize).min(16)].iter().find(|d| (d.usUsagePage, d.usUsage) == (1, 6)).map(|d| d.hwndTarget.0 as isize)
}

/// The file it shows. None when it's closed.
fn shows() -> Option<String> {
    watch(|w| w.window().map(|w| w.get_name().to_string())).flatten()
}

/// From here on, this one has the keyboard, as far as the preview can tell.
fn keyboard_to(which: impl FnOnce(&Hosted) -> HWND + Send + 'static) {
    KEYBOARD.store(on(move |h| which(h).0 as isize), Relaxed);
}

/// To whatever has the keyboard, and to the preview.
fn down(key: VIRTUAL_KEY, letter: Option<char>) {
    let now = Instant::now();
    let _ = watch(move |w| w.key(key.0, true, now));
    post(key, letter);
}

fn post(key: VIRTUAL_KEY, letter: Option<char>) {
    let to = Some(hwnd(KEYBOARD.load(Relaxed)));
    let (message, what) = letter.map_or((WM_KEYDOWN, key.0 as usize), |c| (WM_CHAR, c as usize));
    unsafe { PostMessageW(to, message, WPARAM(what), LPARAM(1)).unwrap() };
}

fn up(key: VIRTUAL_KEY) {
    let now = Instant::now();
    let _ = watch(move |w| w.key(key.0, false, now));
}

fn press(key: VIRTUAL_KEY, letter: Option<char>) {
    down(key, letter);
    up(key);
}

fn space() {
    press(VK_SPACE, Some(' '));
}

fn letter(c: char) {
    press(VIRTUAL_KEY(c.to_ascii_uppercase() as u16), Some(c));
}

fn type_in(what: &str) {
    what.chars().for_each(|c| if c == ' ' { space() } else { letter(c) });
    sleep(Duration::from_millis(100));
}

/// What's in the box that has the keyboard.
fn text() -> String {
    let mut text = [0u16; 200];
    let to = hwnd(KEYBOARD.load(Relaxed));
    let n = unsafe { SendMessageW(to, WM_GETTEXT, Some(WPARAM(200)), Some(LPARAM(text.as_mut_ptr() as isize))) }.0 as usize;
    String::from_utf16_lossy(&text[..n])
}

/// Explorer's own box for changing a name, somewhere inside the list.
fn name_box(list: HWND) -> isize {
    unsafe extern "system" fn each(window: HWND, found: LPARAM) -> windows::core::BOOL {
        let is = explorer::class_of(window) == "Edit";
        if is {
            unsafe { *(found.0 as *mut isize) = window.0 as isize };
        }
        (!is).into()
    }
    let mut found = 0isize;
    let _ = unsafe { EnumChildWindows(Some(list), Some(each), LPARAM(&mut found as *mut isize as isize)) };
    found
}

fn name_at(v: &IFolderView2, i: i32) -> String {
    unsafe { v.GetItem::<IShellItem>(i).unwrap().GetDisplayName(SIGDN_PARENTRELATIVEPARSING).unwrap().to_string().unwrap() }
}

fn choose(name: &'static str) {
    on(move |h| unsafe {
        let v = h.view();
        let i = (0..v.ItemCount(SVGIO_ALLVIEW).unwrap()).find(|i| name_at(&v, *i) == name).unwrap();
        v.SelectItem(i, (SVSI_SELECT.0 | SVSI_DESELECTOTHERS.0 | SVSI_FOCUSED.0) as u32).unwrap();
    });
    sleep(Duration::from_millis(60));
}

fn chosen() -> Option<String> {
    on(|h| explorer::chosen_in(&h.view())).and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
}

fn wait_for(name: Option<&str>) -> bool {
    let right = || {
        sleep(Duration::from_millis(5));
        shows().as_deref() == name
    };
    until(Duration::from_secs(2), right).is_some()
}

/// A Space on its own, not just after another key, so it's only the place that can stop it.
fn lone_space() {
    forget_typing();
    space();
}

/// Nothing opened, and it had the time to.
fn stayed_shut() -> bool {
    sleep(Duration::from_millis(250));
    shows().is_none()
}

fn forget_typing() {
    sleep(peek::PAUSE + Duration::from_millis(50));
}

const FILES: [&str; 8] = ["ab.txt", "b.txt", "blank.txt", "my music.txt", "my notes.txt", "page.html", "things.zip", "zebra.txt"];

pub fn walk(mut out: std::fs::File, only: Option<&str>) -> u8 {
    let folder = std::env::temp_dir().join(format!("desk-search-space-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("inner")).unwrap();
    for f in FILES {
        std::fs::write(folder.join(f), if f == "things.zip" { "PK\u{3}\u{4}\0\0" } else { "some words" }).unwrap();
    }
    host(folder.clone());
    let all = || on(|h| unsafe { h.view().ItemCount(SVGIO_ALLVIEW).unwrap_or(0) }) == 9;
    until(Duration::from_secs(5), all).expect("nine things in the list");
    keyboard_to(|h| list(&h.browser));
    let bad = if only == Some("pause") { pause(&mut out) } else { all_of_it(&mut out) };
    let _ = std::fs::remove_dir_all(&folder);
    bad
}

/// How long Explorer remembers the start of a name.
fn pause(out: &mut std::fs::File) -> u8 {
    for ms in [600, 800, 900, 1000, 1100, 1200, 1300, 1500, 2000] {
        choose("zebra.txt");
        sleep(Duration::from_millis(2500));
        post(VK_A, Some('a'));
        sleep(Duration::from_millis(ms));
        post(VK_B, Some('b'));
        sleep(Duration::from_millis(100));
        let now = chosen();
        let how = if now.as_deref() == Some("ab.txt") { "remembered" } else { "forgotten" };
        writeln!(out, "a, {ms} ms, b: {now:?} is chosen, so the a was {how}").unwrap();
    }
    0
}

fn all_of_it(out: &mut std::fs::File) -> u8 {
    let mut bad = 0;
    let mut check = |what: &str, ok: bool| {
        writeln!(out, "{}  {what}", if ok { "ok    " } else { "WRONG " }).unwrap();
        bad += !ok as u8;
    };
    let made = Arc::new(Made::default());
    let log = Arc::new(Mutex::new(Vec::new()));
    let to = log.clone();
    let folder = on(|h| h.folder.0 as isize);
    let elsewhere = on(|h| h.other.0 as isize);
    let front_is = |window: isize| {
        made.front.store(window, Relaxed);
        let _ = watch(move |w| w.front_is(window));
    };
    made.front.store(elsewhere, Relaxed);
    let p = Peek::start_with(made.clone(), Arc::new(move |l: &str| to.lock().unwrap().push(l.to_owned())));
    until(Duration::from_secs(3), || watch(|_| ()).is_some());
    let listening = || (watch(|w| w.is_listening()) == Some(true), made.listening.load(Relaxed));
    check("with another program in front, it isn't listening", listening() == (false, false));
    front_is(folder);
    check("with Explorer in front, it is", listening() == (true, true) && told().is_some());

    // What it's for.
    choose("page.html");
    OPENED.store(0, Relaxed);
    space();
    check("Space on a file opens it", wait_for(Some("page.html")));
    until(Duration::from_secs(1), || OPENED.load(Relaxed) > 0);
    let first = OPENED.load(Relaxed);
    let ours = watch(|w| w.ear());
    check("Windows still tells us about keys, though the toolkit has made a window since", told().is_some() && told() == ours);
    let quiet = || unsafe {
        FindWindowW(None, w!("Rocker preview")).is_ok_and(|w| {
            let mut now = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
            GetGUIThreadInfo(GetWindowThreadProcessId(w, None), &mut now).unwrap();
            GetWindowLongPtrW(w, GWL_EXSTYLE) & WS_EX_NOACTIVATE.0 as isize != 0 && now.hwndActive != w && now.hwndFocus != w
        })
    };
    check("the preview didn't take the keyboard, and a click on it can't", until(Duration::from_millis(500), quiet).is_some());
    check("the Space did nothing else in Explorer", chosen().as_deref() == Some("page.html"));
    press(VK_DOWN, None);
    check("the down arrow moves on, and the preview follows", wait_for(Some("things.zip")) && chosen().as_deref() == Some("things.zip"));
    press(VK_UP, None);
    press(VK_UP, None);
    check("two up, fast", wait_for(Some("my notes.txt")));
    press(VK_HOME, None);
    check("Home, to a folder", wait_for(Some("inner")));
    choose("zebra.txt");
    check("another file is chosen with no key at all, as a click does", wait_for(Some("zebra.txt")));
    letter('b');
    check("jumping to a name by typing", wait_for(Some("b.txt")));
    forget_typing();
    space();
    check("Space again closes it", wait_for(None));
    space();
    check("and opens it again", wait_for(Some("b.txt")));
    press(VK_ESCAPE, None);
    check("Escape closes it", wait_for(None));
    (0..12).for_each(|_| down(VK_SPACE, Some(' ')));
    let opened = wait_for(Some("b.txt"));
    sleep(Duration::from_millis(300));
    check("held down, it opens once and stays", opened && shows().is_some());
    up(VK_SPACE);
    on(|h| unsafe { h.view().SelectItem(-1, SVSI_DESELECTOTHERS.0 as u32).unwrap() });
    check("when nothing's chosen any more, it closes", wait_for(None));
    let third = on(|h| unsafe {
        let v = h.view();
        (0..4).for_each(|i| v.SelectItem(i, (SVSI_SELECT.0 | if i == 2 { SVSI_FOCUSED.0 } else { 0 }) as u32).unwrap());
        name_at(&v, 2)
    });
    space();
    check("with four chosen, it shows the one the keyboard is on", wait_for(Some(&third)));
    press(VK_ESCAPE, None);

    // Never while he's typing, and the Space has to arrive where he's typing it.
    choose("zebra.txt");
    forget_typing();
    for c in "my n".chars() {
        type_in(c.encode_utf8(&mut [0; 4]));
    }
    check("a Space in the middle of a name he's jumping to", stayed_shut() && chosen().as_deref() == Some("my notes.txt"));
    forget_typing();
    choose("zebra.txt");
    on(|h| unsafe {
        let v = h.view();
        let i = v.GetFocusedItem().unwrap();
        v.SelectItem(i, (SVSI_SELECT.0 | SVSI_FOCUSED.0 | SVSI_EDIT.0) as u32).unwrap();
    });
    sleep(Duration::from_millis(200));
    let name_box = on(|h| name_box(list(&h.browser)));
    check("Explorer's own box for changing a name is there", name_box != 0);
    if name_box != 0 {
        KEYBOARD.store(name_box, Relaxed);
        type_in(" ");
        check("changing a name: the first key is a Space", stayed_shut() && text().contains(' '));
        forget_typing();
        type_in("a b");
        check("changing a name: a Space between words", stayed_shut() && text().contains("a b"));
        press(VK_ESCAPE, None);
        sleep(Duration::from_millis(150));
    }
    forget_typing();
    keyboard_to(|h| h.address);
    type_in(" c");
    check("the address bar, as an ordinary text box", stayed_shut() && text() == " c");
    forget_typing();
    keyboard_to(|h| h.other);
    lone_space();
    check("the search box, as a kind of box it has never heard of, with no cursor", stayed_shut());
    keyboard_to(|h| h.tree);
    lone_space();
    check("the folder tree", stayed_shut());
    front_is(on(|h| h.dialog.0 as isize));
    keyboard_to(|h| list(&h.dialog_browser));
    lone_space();
    check("a dialog, with the very same list in it", stayed_shut() && listening() == (false, false));
    front_is(folder);
    keyboard_to(|h| list(&h.browser));
    choose("ab.txt");
    send(|h| unsafe {
        let menu = CreatePopupMenu().unwrap();
        AppendMenuW(menu, MF_STRING, 1, w!("Open")).unwrap();
        let _ = TrackPopupMenu(menu, TPM_LEFTALIGN, 200, 200, None, h.folder, None);
        let _ = DestroyMenu(menu);
    });
    sleep(Duration::from_millis(200));
    let menu = unsafe { FindWindowW(w!("#32768"), None) }.is_ok();
    forget_typing();
    let now = Instant::now();
    let _ = watch(move |w| w.key(VK_SPACE.0, true, now));
    up(VK_SPACE);
    check("a menu that's open", menu && stayed_shut());
    on(|_| unsafe { drop(EndMenu()) });
    sleep(Duration::from_millis(200));
    made.held.store(true, Relaxed);
    lone_space();
    check("with Ctrl, Shift, Alt, or the Windows key", stayed_shut());
    made.held.store(false, Relaxed);
    made.powertoys.store(true, Relaxed);
    let asked = made.asked.load(Relaxed);
    lone_space();
    check("while PowerToys is running", stayed_shut() && made.asked.load(Relaxed) == asked);
    made.powertoys.store(false, Relaxed);

    // He's faster than it is.
    made.slow.store(true, Relaxed);
    let asked = || made.asked.load(Relaxed);
    let before = asked();
    lone_space();
    keyboard_to(|h| h.address);
    sleep(Duration::from_millis(400));
    check("he went to the address bar before it was ready", stayed_shut() && asked() == before + 1);
    keyboard_to(|h| list(&h.browser));
    space();
    space();
    sleep(Duration::from_millis(400));
    check("Space twice, before it was ready", stayed_shut() && asked() == before + 2);
    made.slow.store(false, Relaxed);
    lone_space();
    let open = wait_for(Some("ab.txt"));
    front_is(elsewhere);
    check("another window comes to the front: it closes, and stops listening", open && wait_for(None) && listening() == (false, false) && told().is_none());
    let before = asked();
    lone_space();
    check("a Space there isn't looked at", stayed_shut() && asked() == before);
    let desktop = on(|h| h.desktop.0 as isize);
    keyboard_to(|h| h.icons);
    check("the desktop's older kind of list counts", made.list_has_keyboard(desktop));

    // Times.
    front_is(folder);
    keyboard_to(|h| list(&h.browser));
    forget_typing();
    let mut times = Vec::new();
    for _ in 0..10 {
        OPENED.store(0, Relaxed);
        space();
        until(Duration::from_secs(2), || OPENED.load(Relaxed) > 0);
        times.push(OPENED.load(Relaxed) as f64 / 1000.0);
        sleep(Duration::from_millis(60));
        space();
        wait_for(None);
    }
    times.sort_by(f64::total_cmp);
    let (cpu, from) = (processor(), Instant::now());
    sleep(Duration::from_secs(10));
    let (idle, seconds) = (processor() - cpu, from.elapsed().as_secs_f64());
    let cpu = processor();
    (0..1000).for_each(|i| front_is(if i % 2 == 0 { elsewhere } else { folder }));
    let each = (processor() - cpu) / 1000.0;
    p.stop();
    check("switched off, there's nothing left of it", watch(|_| ()).is_none() && !made.listening.load(Relaxed));
    let quick = Peek::start_with(made.clone(), Arc::new(|_: &str| ()));
    quick.stop();
    check("on and off again at once leaves nothing either", watch(|_| ()).is_none() && !made.listening.load(Relaxed));
    check("nothing went wrong on the way", log.lock().unwrap().is_empty());
    writeln!(out, "Space to drawn: the first {:.1} ms, then slowest {:.1}, middle {:.1}, of 10", first as f64 / 1000.0, times[9], times[5]).unwrap();
    writeln!(out, "idle, switched on: {idle:.1} ms of processor time in {seconds:.0} s. Each change of window: {each:.3} ms at most").unwrap();
    log.lock().unwrap().iter().for_each(|l| writeln!(out, "log: {l}").unwrap());
    bad
}
