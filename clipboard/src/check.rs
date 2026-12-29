//! A quick look at every part of Windows, and of his browsers and password managers, that the clipboard history leans
//! on, for after an update. It shows no window and changes nothing. It copies and pastes on a clipboard of its own,
//! in a program of its own, because there's no way back from [`Station::new`].

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use desk_search::stage;

use crate::board::{Copied, NEVER, OURS, What, Why, ZERO};
use crate::keep::lock;
use crate::lock::Key;
use crate::picture::{self, Picture};
use crate::shape;
use crate::store::{Head, Kind, Part, Store};
use crate::win::{self, Back, Hears, Listener, Station};

/// What was looked at, and how it went.
pub type Line = (&'static str, Result<String, String>);

/// It has a thread of its own, because Windows only moves one that hasn't made a window yet.
pub fn all() -> Vec<Line> {
    let ended = |_| vec![("The check itself", Err("it stopped halfway".into()))];
    std::thread::spawn(look).join().unwrap_or_else(ended)
}

fn look() -> Vec<Line> {
    // The toolkit first, while this is still an ordinary program.
    let toolkit = stage::start().map(|_| "starts".into());
    let folder = std::env::temp_dir().join(format!("desk-clipboard-check-{}", std::process::id()));
    let store = storing(&folder);
    let _ = fs::remove_dir_all(&folder);
    let mut lines = vec![
        ("Locking", locking()),
        ("Storing and forgetting", store),
        ("Pictures", pictures()),
        ("Shapes of keys", shapes()),
    ];
    lines.extend(isolated_copies());
    lines.extend(marks());
    lines.push(("Window toolkit", toolkit));
    lines
}

/// Run only in a dedicated process. The new window station lasts until exit.
pub fn isolated_copies() -> Vec<Line> {
    match Station::new() {
        Ok(s) => copying(s),
        Err(e) => vec![("A clipboard of its own", Err(e))],
    }
}

fn locking() -> Result<String, String> {
    let (key, wrapped) = Key::new().map_err(|e| e.to_string())?;
    let sealed = key.seal(b"1", b"nothing secret").map_err(|e| e.to_string())?;
    let again = Key::unwrap(&wrapped).map_err(|e| e.to_string())?;
    if again.open(b"1", &sealed).as_deref() != Some(b"nothing secret") {
        return Err("what was locked didn't come back".into());
    }
    if again.open(b"2", &sealed).is_some() {
        return Err("it opens what it shouldn't".into());
    }
    Ok("with his Windows sign-in, and it opens again".into())
}

fn storing(folder: &Path) -> Result<String, String> {
    let went = || -> std::io::Result<bool> {
        let head = |text: &str| Head { kind: Kind::Text, first: 1, mark: text.len() as u64, from: String::new(), text: text.into(), size: [4, 0], cut: false, folder: false };
        let mut s = Store::open(folder, 1)?;
        let gone = s.add(head("goes"), vec![(Part::Html, b"goes too".to_vec())], 1)?;
        s.add(head("stays"), vec![], 1)?;
        s.settle()?;
        let readable = fs::read(folder.join("a.clips"))?.windows(5).any(|w| w == b"stays");
        s.forget(gone)?;
        drop(s);
        let left = Store::open(folder, 1)?.read()?;
        Ok(!readable && left.len() == 1 && left[0].2.text == "stays")
    };
    match went() {
        Ok(true) => Ok("both work, and nothing on the disk can be read".into()),
        Ok(false) => Err("the wrong things were left, or the disk can be read".into()),
        Err(e) => Err(e.to_string()),
    }
}

fn pictures() -> Result<String, String> {
    let p = Picture { wide: 3, tall: 2, dots: (0..24).map(|i| if i % 4 == 3 { 255 } else { i * 10 }).collect() };
    let same = |q: Option<Picture>| q.is_some_and(|q| (q.wide, q.tall, &q.dots) == (p.wide, p.tall, &p.dots));
    let png = picture::to_png(&p).ok_or("it can't make one")?;
    if same(picture::from_png(&png)) && same(picture::from_dib(&picture::to_dib(&p))) { Ok("come back the same".into()) } else { Err("don't come back the same".into()) }
}

/// Made up, and in two halves so nothing that scans this file takes it for a real one.
fn secret() -> String {
    ["ghp_", "x7Kq2ZbV9mTn4RwL8sYd3HcF6jPa1GeU5oBi"].concat()
}

fn shapes() -> Result<String, String> {
    if !shape::is_secret(&secret()) || shape::is_secret("Thanks, Tuesday works for me.") { Err("wrong".into()) } else { Ok("right".into()) }
}

enum Heard {
    Copied(Copied),
    Skipped(Why),
    Log(String),
}

/// What it hears goes to the first, and whether Windows is telling it about copies goes to the second.
struct Ear(Mutex<std::sync::mpsc::Sender<Heard>>, Mutex<std::sync::mpsc::Sender<bool>>);
impl Ear {
    fn say(&self, h: Heard) {
        let _ = lock(&self.0).send(h);
    }
}
impl Hears for Ear {
    fn listening(&self, ready: bool) {
        let _ = lock(&self.1).send(ready);
    }
    fn copied(&self, c: Copied) {
        self.say(Heard::Copied(c));
    }
    fn skipped(&self, why: Why) {
        self.say(Heard::Skipped(why));
    }
    fn log(&self, line: &str) {
        self.say(Heard::Log(line.into()));
    }
}

/// Copies as other programs would, and listens as Desk Control does.
fn copying(s: Station) -> Vec<Line> {
    let ((say, hear), (tell, ready)) = (channel(), channel());
    let listener = match Listener::start(Arc::new(Ear(Mutex::new(say), Mutex::new(tell))), Some(s)) {
        Ok(l) => l,
        Err(e) => return vec![("Listening", Err(e))],
    };
    listener.turn(true);
    // A copy made before Windows has it on the list is never heard, so this waits until it is, not for a set time.
    if ready.recv_timeout(Duration::from_secs(10)) != Ok(true) {
        return vec![("Listening", Err("Windows didn't start telling it about copies".into()))];
    }
    let lines = vec![
        ("Listening", listening(s, &hear)),
        ("Private copies and keys", private(s, &hear)),
        ("Putting it back", back(s, &hear, &listener)),
        ("Off means off", {
            listener.turn(false);
            // Its thread does things in order, so by the time this is back it's off.
            listener.put(Back { text: Some("x".into()), ..Back::default() }).and_then(|_| {
                s.copy(&[("text", &win::as_text("nobody hears this"))])?;
                if hear.recv_timeout(Duration::from_millis(200)).is_ok() { Err("it still heard a copy".into()) } else { Ok("it hears nothing".into()) }
            })
        }),
    ];
    drop(listener);
    lines
}

fn next(hear: &Receiver<Heard>) -> Result<Heard, String> {
    match hear.recv_timeout(Duration::from_secs(3)) {
        Ok(Heard::Log(l)) => Err(l),
        Ok(h) => Ok(h),
        Err(_) => Err("Windows didn't say anything was copied".into()),
    }
}

fn listening(s: Station, hear: &Receiver<Heard>) -> Result<String, String> {
    let kept = |copied: Heard, wanted: &dyn Fn(&What) -> bool, what: &str| match copied {
        Heard::Copied(c) if wanted(&c.what) => Ok(()),
        _ => Err(format!("a copy of {what} came out wrong")),
    };
    s.copy(&[("text", &win::as_text("Self-check, \u{5E9}\u{5DC}\u{5D5}\u{5DD} \u{1F324}"))])?;
    kept(next(hear)?, &|w| matches!(w, What::Text { text, .. } if text == "Self-check, \u{5E9}\u{5DC}\u{5D5}\u{5DD} \u{1F324}"), "text")?;
    let files = [PathBuf::from(r"C:\Windows\notepad.exe"), PathBuf::from(r"C:\Windows")];
    s.copy(&[("files", &win::as_files(&files))])?;
    kept(next(hear)?, &|w| matches!(w, What::Files(f) if *f == files), "files")?;
    let p = Picture { wide: 2, tall: 2, dots: [[9, 90, 200, 255]; 4].concat() };
    s.copy(&[("PNG", &picture::to_png(&p).ok_or("it can't make a picture")?)])?;
    kept(next(hear)?, &|w| matches!(w, What::Picture(_)), "a picture")?;
    Ok("text, files, and pictures are heard".into())
}

fn private(s: Station, hear: &Receiver<Heard>) -> Result<String, String> {
    let text = win::as_text("This is only a test, and it's ordinary text.");
    let marks = NEVER.map(|n| (n, vec![1u8])).into_iter().chain(ZERO.map(|n| (n, vec![0u8; 4])));
    let mut n = 0;
    for (name, bytes) in marks {
        s.copy(&[(name, &bytes), ("text", &text)])?;
        if !matches!(next(hear)?, Heard::Skipped(Why::Private)) {
            return Err(format!("a copy marked {name} was kept"));
        }
        n += 1;
    }
    s.copy(&[("text", &win::as_text(&secret()))])?;
    if !matches!(next(hear)?, Heard::Skipped(Why::Secret)) {
        return Err("an invented key was kept".into());
    }
    Ok(format!("all {n} marks are obeyed, and an invented key without one is refused"))
}

fn back(s: Station, hear: &Receiver<Heard>, listener: &Listener) -> Result<String, String> {
    let text = "Back again, 82 cm";
    listener.put(Back { text: Some(text.into()), html: Some(b"<b>Back</b>".to_vec()), ..Back::default() })?;
    for name in ["CanIncludeInClipboardHistory", "CanUploadToCloudClipboard"] {
        if s.look(name).is_none_or(|bytes| !bytes.starts_with(&0u32.to_le_bytes())) {
            return Err(format!("restored copy did not opt out of {name}"));
        }
    }
    if s.look("text").is_none_or(|b| !b.starts_with(&win::as_text(text))) || s.look("HTML Format").is_none() || s.look(OURS).is_none() {
        return Err("it isn't all there".into());
    }
    if hear.recv_timeout(Duration::from_millis(200)).is_ok() { Err("it was kept a second time".into()) } else { Ok("it's all there, and it isn't kept twice".into()) }
}

/// Whether the programs he has still use the marks this relies on. The names are inside them, so an update that
/// drops one shows up here. What isn't installed is left out.
fn marks() -> Vec<Line> {
    let home = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
    let (one, many) = (|p: &str| Some(PathBuf::from(p)), |folder: PathBuf, rest: &str| newest(&folder, rest));
    let looks: [(&'static str, Option<PathBuf>, &[&str]); 5] = [
        ("Firefox's marks", one(r"C:\Program Files\Mozilla Firefox\xul.dll"), &[NEVER[0], ZERO[0]]),
        ("Chrome's marks", many(r"C:\Program Files\Google\Chrome\Application".into(), "chrome.dll"), &[ZERO[0], crate::board::PAGE]),
        ("Edge's marks", many(r"C:\Program Files (x86)\Microsoft\Edge\Application".into(), "msedge.dll"), &[ZERO[0], crate::board::PAGE]),
        ("Proton Pass's marks", many(home.join("ProtonPass"), r"resources\app.asar"), &[ZERO[0]]),
        ("Bitwarden's marks", one(&home.join(r"Programs\Bitwarden\resources\app.asar.unpacked").to_string_lossy()).and_then(|f| native(&f)), &[NEVER[0], ZERO[0]]),
    ];
    let look = |(name, file, wanted): (&'static str, Option<PathBuf>, &[&str])| {
        let file = file.filter(|f| f.exists())?;
        Some((name, match missing(&file, wanted) {
            Ok(None) => Ok("still there".into()),
            Ok(Some(gone)) => Err(format!("{gone} isn't in {} any more", file.display())),
            Err(e) => Err(format!("{}: {e}", file.display())),
        }))
    };
    looks.into_iter().filter_map(look).collect()
}

/// The newest numbered folder in here that has this file.
fn newest(folder: &Path, file: &str) -> Option<PathBuf> {
    let number = |p: &Path| -> Vec<u32> { p.file_name().unwrap_or_default().to_string_lossy().trim_start_matches("app-").split('.').map_while(|n| n.parse().ok()).collect() };
    let all = fs::read_dir(folder).ok()?.flatten().map(|e| e.path());
    all.filter(|p| !number(p).is_empty() && p.join(file).exists()).max_by_key(|p| number(p)).map(|p| p.join(file))
}

/// The part of Bitwarden that copies, however deep it is.
fn native(folder: &Path) -> Option<PathBuf> {
    fs::read_dir(folder).ok()?.flatten().find_map(|e| {
        let (path, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
        if path.is_dir() { native(&path) } else { (name.starts_with("desktop_napi") && name.ends_with("x64-msvc.node")).then_some(path) }
    })
}

/// The first of these names that isn't in the file, either way Windows spells them.
fn missing(file: &Path, names: &[&str]) -> std::io::Result<Option<String>> {
    let spelled: Vec<[Vec<u8>; 2]> = names.iter().map(|n| [n.as_bytes().to_vec(), n.encode_utf16().flat_map(u16::to_le_bytes).collect()]).collect();
    let (mut found, mut file) = (vec![false; names.len()], File::open(file)?);
    // A piece at a time, each one starting a little before the last ended.
    let (mut piece, mut kept) = (vec![0u8; 4 << 20], 0);
    loop {
        let n = file.read(&mut piece[kept..])?;
        if n == 0 || found.iter().all(|f| *f) {
            return Ok(found.iter().position(|f| !f).map(|i| names[i].into()));
        }
        let end = kept + n;
        for (f, ways) in found.iter_mut().zip(&spelled) {
            *f = *f || ways.iter().any(|w| holds(&piece[..end], w));
        }
        kept = end.min(256);
        piece.copy_within(end - kept..end, 0);
    }
}

/// Skips along by the first letter, which is a capital and not common.
fn holds(all: &[u8], wanted: &[u8]) -> bool {
    let mut from = 0;
    while let Some(i) = all[from..].iter().position(|b| *b == wanted[0]) {
        if all[from + i..].starts_with(wanted) {
            return true;
        }
        from += i + 1;
    }
    false
}
