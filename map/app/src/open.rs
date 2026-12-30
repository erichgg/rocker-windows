//! Opens the real thing: a chat in T3 Code, a file in its own app, a folder in Explorer. It never runs a script, and it
//! never moves, renames, or deletes anything.

use crate::pictures::wide;
use crate::tree::{Node, What};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, CreateWindowExW, DestroyWindow, HWND_MESSAGE, SW_SHOWNORMAL, WINDOW_EX_STYLE, WINDOW_STYLE};
use windows::core::{PCWSTR, w};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act { Open, Show, CopyLink, CopyPath, CopyResume, CopyName, Parent, Fold, Everything, Peek, Library, Reads }

impl Act {
    pub fn label(self, n: &Node) -> &'static str {
        match self {
            Act::Open if matches!(n.what, What::Chat | What::Helper | What::Far) => "Open chat",
            Act::Open if n.what == What::Session => "Open its folder",
            Act::Open => "Open",
            Act::Show => "Show in folder",
            Act::CopyLink => "Copy link",
            Act::CopyPath => "Copy path",
            Act::CopyResume => "Copy resume command",
            Act::CopyName => "Copy name",
            Act::Parent => "Open the chat it's from",
            Act::Fold => if n.open { "Fold" } else { "Unfold" },
            Act::Everything => "Show everything",
            Act::Peek => "Peek",
            Act::Library => "Read in the Library",
            Act::Reads => "What it read",
        }
    }
}

/// What can be done with this card. The first is what Enter and a double click do.
pub fn acts(n: &Node) -> Vec<Act> {
    let mut v = match n.what {
        What::Chat | What::Helper | What::Far if link(n).is_some() => vec![Act::Open, Act::CopyLink],
        What::Session if n.id.matches(':').count() == 1 && n.path.is_some() => vec![Act::CopyResume, Act::Open],
        What::Session if n.id.matches(':').count() == 1 => vec![Act::CopyResume],
        What::Job if n.id.starts_with("scheduled:") => if n.path.is_some() { vec![Act::Open, Act::Show, Act::CopyPath] } else { vec![Act::CopyName] },
        What::Chat | What::Helper | What::Far | What::Session | What::Job => vec![Act::Parent],
        What::File | What::Page | What::Picture if n.path.is_some() => vec![Act::Open, Act::Show, Act::CopyPath, Act::Peek],
        What::Tool | What::Find if n.path.is_some() => vec![Act::Open, Act::Show, Act::CopyPath],
        What::Folder | What::Project | What::Area if n.path.is_some() => vec![Act::Open, Act::CopyPath],
        What::Pc => vec![Act::Everything],
        What::List => vec![Act::Fold],
        _ => vec![Act::CopyName],
    };
    if n.hidden { v.retain(|a| *a != Act::Peek) }
    if !n.kids.is_empty() && !v.contains(&Act::Fold) && n.what != What::Pc { v.push(Act::Fold) }
    v
}

fn safe(id: &str) -> String {
    id.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// `chat:<environment>:<thread>`, as the address T3 Code answers to.
pub fn link(n: &Node) -> Option<String> {
    let (env, thread) = n.id.strip_prefix("chat:")?.split_once(':')?;
    Some(format!("t3code://threads/{}/{}", safe(env), safe(thread)))
}

/// How to pick up a chat that ran outside T3.
fn resume(n: &Node) -> Option<String> {
    let (who, id) = n.id.split_once(':')?;
    if !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') { return None }
    let go = match who { "claude" => format!("claude --resume {id}"), "codex" => format!("codex resume {id}"), _ => return None };
    Some(match n.path.as_deref() { Some(p) => format!("cd \"{}\"; {go}", p.replace('/', "\\")), None => go })
}

/// Whether it's another copy that would open: the one this chat changed is gone, and the project still has its own.
pub fn stand_in(n: &Node) -> bool { n.path.as_deref().is_some_and(|p| p.lines().count() > 1 && p.lines().next().is_some_and(|p| !Path::new(p).exists())) && place(n).is_some() }

/// The first of its places that's there.
pub fn place(n: &Node) -> Option<PathBuf> { n.path.as_deref()?.lines().map(|p| PathBuf::from(p.replace('/', "\\"))).find(|p| p.exists()) }

/// What opens in its own app. Anything that could run opens in Notepad instead.
fn opens(p: &Path) -> bool {
    let end = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    p.is_dir() || matches!(end.as_str(), "md" | "txt" | "pdf" | "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "avif" | "svg" | "csv" | "json" | "html" | "htm" | "docx" | "xlsx" | "pptx" | "mp4" | "mov" | "mp3" | "wav" | "zip")
}

fn run(what: &str, with: Option<&str>) -> Result<(), String> {
    let (f, v) = (wide(Path::new(what)), wide(Path::new("open")));
    let a = with.map(|w| wide(Path::new(w)));
    // SAFETY: strings that outlive the call. Whatever opens may come to the front, since he asked for it.
    let r = unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        ShellExecuteW(None, PCWSTR(v.as_ptr()), PCWSTR(f.as_ptr()), a.as_ref().map_or(PCWSTR::null(), |a| PCWSTR(a.as_ptr())), None, SW_SHOWNORMAL).0 as usize
    };
    match r { 33.. => Ok(()), 2 | 3 => Err("it isn't there any more".into()), 5 => Err("Windows wouldn't allow it".into()), 31 => Err("no app opens this kind".into()), n => Err(format!("Windows said error {n}")) }
}

const TEST_KEY: &str = r"Software\pc-map-test\t3code";

fn use_receiver(picture: bool, key: Option<&str>) -> bool {
    picture && key == Some(TEST_KEY)
}

/// Only an off-screen test may address the dedicated receiver. A missing
/// receiver never falls through to the desktop or the real protocol handler.
fn receive(link: &str) -> Result<(), String> {
    use windows::Win32::System::Registry::*;
    use windows::Win32::UI::Shell::*;
    use windows::core::HSTRING;
    let mut key = HKEY::default();
    let name = HSTRING::from(TEST_KEY);
    let uri = HSTRING::from(link);
    // SAFETY: the read-only key and both strings live through the synchronous call.
    unsafe {
        RegOpenKeyExW(HKEY_CURRENT_USER, &name, None, KEY_READ, &mut key)
            .ok().map_err(|_| "no test receiver".to_owned())?;
        let mut launch = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_CLASSKEY | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
            hkeyClass: key, lpVerb: w!("open"), lpFile: PCWSTR(uri.as_ptr()), nShow: 0,
            ..Default::default()
        };
        let result = ShellExecuteExW(&mut launch);
        let _ = RegCloseKey(key);
        result.map_err(|_| "the test receiver could not open the link".into())
    }
}

#[test]
fn receiver_is_only_for_offscreen_pictures() {
    assert!(!use_receiver(false, Some(TEST_KEY)));
    assert!(!use_receiver(true, None));
    assert!(!use_receiver(true, Some(r"Software\Classes\t3code")));
    assert!(use_receiver(true, Some(TEST_KEY)));
}

/// Does it, away from the window's own thread. The answer is what the window says: well done, or why not.
pub fn act(a: Act, n: &Node) -> Result<String, String> {
    if std::env::var_os("PC_MAP_PRACTICE").is_some() || std::env::args().nth(1).is_some_and(|v| v.starts_with("time-")) {
        return Err("External actions are off during timing tests".into())
    }
    let picture = std::env::args_os().nth(1).is_some_and(|v| v == "picture");
    if picture {
        if a == Act::Open && use_receiver(picture, std::env::var("PC_MAP_T3_KEY").ok().as_deref()) {
            let uri = link(n).ok_or("only a T3 chat can be tested")?;
            return receive(&uri).map(|_| "Sent to the test receiver".into());
        }
        return Err("External actions are off while taking pictures".into())
    }
    let sorry = |why: &str| format!("Couldn't open {}: {why}.", n.name);
    match a {
        Act::Open if n.id.starts_with("chat:") => {
            let l = link(n).ok_or_else(|| sorry("it has no address"))?;
            run(&l, None).map(|_| format!("Opening {} in T3 Code", n.name)).map_err(|e| sorry(&e))
        }
        Act::Open => {
            let p = place(n).ok_or_else(|| sorry("it isn't there any more"))?;
            let s = p.to_string_lossy().into_owned();
            if opens(&p) { run(&s, None).map_err(|e| sorry(&e))? } else { run("notepad.exe", Some(&format!("\"{s}\""))).map_err(|e| sorry(&e))? }
            Ok(if stand_in(n) { format!("Opened the project's own {}. The copy this chat changed is gone.", n.name) } else { format!("Opened {}", n.name) })
        }
        Act::Show => {
            // If the file is gone, the nearest folder that's still there.
            let near = place(n).or_else(|| { let p = PathBuf::from(n.path.as_deref()?.lines().next()?.replace('/', "\\")); p.ancestors().skip(1).find(|p| p.is_dir()).map(Path::to_path_buf) }).ok_or_else(|| sorry("its folder isn't there any more"))?;
            if near.is_dir() { run(&near.to_string_lossy(), None).map_err(|e| sorry(&e))?; return Ok(format!("{} isn't there any more. This is where it was.", n.name)) }
            let w = wide(&near);
            // SAFETY: the list Windows makes for this path is freed once the folder is shown.
            unsafe {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let id = ILCreateFromPathW(PCWSTR(w.as_ptr()));
                if id.is_null() { return Err(sorry("Windows can't find it")) }
                let r = SHOpenFolderAndSelectItems(id, None, 0);
                ILFree(Some(id));
                r.map_err(|_| sorry("Explorer didn't answer"))?;
            }
            Ok(format!("Showing {}", n.name))
        }
        Act::CopyLink => copy(&link(n).ok_or_else(|| sorry("it has no address"))?).map(|_| "Copied the link".into()),
        Act::CopyPath => copy(&place(n).map(|p| p.to_string_lossy().into_owned()).or_else(|| Some(n.path.as_deref()?.lines().next()?.replace('/', "\\"))).ok_or("It has no path")?).map(|_| "Copied the path".into()),
        Act::CopyResume => copy(&resume(n).ok_or("It can't be picked up again")?).map(|_| "Copied. Paste it in a terminal to pick this chat up again.".into()),
        Act::CopyName => copy(&n.name).map(|_| "Copied the name".into()),
        Act::Parent | Act::Fold | Act::Everything | Act::Peek | Act::Library | Act::Reads => Ok(String::new()),
    }
}

fn copy(s: &str) -> Result<(), String> {
    let w: Vec<u16> = s.encode_utf16().chain([0]).collect();
    let sorry = |_| "Couldn't copy it: another app is using the clipboard.".to_owned();
    // SAFETY: the memory is filled before Windows takes it over, and the clipboard is always closed. The clipboard needs an
    // owner to be written to, so this thread makes a window nobody sees, and takes it away again.
    unsafe {
        // The words are ready before anything on the clipboard is cleared, so a failure leaves what was there.
        let m = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2).map_err(|_| "Couldn't copy it: Windows is out of memory.".to_owned())?;
        let p = GlobalLock(m) as *mut u16;
        if p.is_null() { return Err("Couldn't copy it: Windows is out of memory.".into()) }
        std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
        let _ = GlobalUnlock(m);
        let own = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), PCWSTR::null(), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).map_err(sorry)?;
        let mut tries = 0;
        let open = loop { match OpenClipboard(Some(own)) { Ok(()) => break Ok(()), Err(e) if tries > 20 => break Err(e), Err(_) => { tries += 1; std::thread::sleep(std::time::Duration::from_millis(20)) } } };
        let done = open.and_then(|_| {
            let r = EmptyClipboard().and_then(|_| SetClipboardData(13, Some(HANDLE(m.0)))).map(|_| ());
            let _ = CloseClipboard();
            r
        });
        let _ = DestroyWindow(own);
        done.map_err(sorry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_chat_has_the_address_t3_answers_to() {
        let mut t = crate::tree::Tree::default();
        let i = t.add(crate::tree::NONE, "chat:c3bd:thread:a%3Ab/c", What::Helper, crate::tree::Kind::Chat, "x".into(), 0.);
        assert_eq!(link(&t.nodes[i as usize]).unwrap(), "t3code://threads/c3bd/thread%3Aa%253Ab%2Fc");
    }
    /// Run by itself: it moves this process to a clipboard of its own, so his is never touched.
    /// `cargo test -p pc-map copied_words -- --ignored`
    #[test]
    #[ignore]
    fn copied_words_are_on_the_clipboard() {
        use windows::Win32::System::DataExchange::GetClipboardData;
        use windows::Win32::System::StationsAndDesktops::*;
        std::thread::spawn(|| unsafe {
            let s = CreateWindowStationW(PCWSTR::null(), 0, 0x37f, None).unwrap();
            SetProcessWindowStation(s).unwrap();
            let d = CreateDesktopW(w!("quiet"), PCWSTR::null(), None, DESKTOP_CONTROL_FLAGS(0), 0x1ff, None).unwrap();
            SetThreadDesktop(d).unwrap();
            for s in ["t3code://threads/a/b", "C:\\Studio\\né"] {
                copy(s).unwrap();
                OpenClipboard(None).unwrap();
                let h = GetClipboardData(13).unwrap();
                assert_eq!(PCWSTR(h.0 as *const u16).to_string().unwrap(), s);
                CloseClipboard().unwrap();
            }
        }).join().unwrap();
    }
    #[test]
    fn a_script_never_runs() {
        for f in ["a.ps1", "a.bat", "a.cmd", "a.exe", "a.py", "a.vbs", "a.js", "a.reg", "a.lnk", "a.msi", "a.pyw", "a.hta", "a.url", "a"] { assert!(!opens(Path::new(f)), "{f}") }
    }
}

/// A web page, in his own browser. Nothing but a web address gets through.
pub fn web(url: &str) -> Result<String, String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.contains(['"', ' ', '\n']) { return Err("That link isn't a web address.".into()) }
    run(url, None).map(|_| "Opened in your browser".into()).map_err(|e| format!("Couldn't open that page: {e}."))
}
