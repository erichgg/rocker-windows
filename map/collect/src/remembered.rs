//! Which chats changed or opened a file in Life, or worked there, by their IDs and nothing else. T3 deletes old edits and keeps the chat with its name:
//! after 30 days without use, or 2 for a helper. So what was seen once is kept here, in this user's own app data.
//! It's never part of a map, a log, or a report.
use super::*;
use std::collections::BTreeSet;
use std::sync::Mutex;

const FILES: [&str; 2] = ["private-chats.json", "private-chats.copy.json"];

#[derive(Clone, Default)]
pub(super) struct Remembered {
    pub ids: BTreeSet<String>,
    /// Whether both files hold all of them.
    pub saved: bool,
    /// The two files as they were when they were last read or written here, so what another map adds is noticed.
    pub seen: [Option<(std::time::SystemTime, u64)>; 2],
}
#[derive(Serialize, serde::Deserialize)]
struct Stored {
    version: u32,
    sum: String,
    chats: BTreeSet<String>,
}
enum Found {
    Good(BTreeSet<String>),
    Missing,
    /// It was read, and it isn't what was written.
    Damaged,
    /// It's there, but another program holds it, so nobody can tell what's in it.
    Held,
    /// A newer map wrote it. It may know more than this one can read, so it's left alone.
    Newer(BTreeSet<String>),
}

pub(super) fn folder(home: &Path) -> PathBuf {
    let own = std::env::var_os("USERPROFILE").is_some_and(|h| Path::new(&h) == home);
    let data = std::env::var_os("LOCALAPPDATA").filter(|_| own).map_or_else(|| home.join("AppData/Local"), PathBuf::from);
    data.join("Rocker Map")
}
/// Another folder of this user's, away from the first, for the note that this PC has had settings.
pub(super) fn second_folder(home: &Path) -> PathBuf {
    let own = std::env::var_os("USERPROFILE").is_some_and(|h| Path::new(&h) == home);
    let data = std::env::var_os("APPDATA").filter(|_| own).map_or_else(|| home.join("AppData/Roaming"), PathBuf::from);
    data.join("Rocker Map")
}
/// Whether any chat is on the list, or could be: another program can hold it. A list of nobody says nothing.
pub(super) fn any(home: &Path) -> bool {
    [folder(home), folder(home).with_file_name("PC map")].iter().any(|dir|
        FILES.iter().any(|f| match find(&dir.join(f)) {
        Found::Good(ids) | Found::Newer(ids) => !ids.is_empty(),
        Found::Held | Found::Damaged => true,
        Found::Missing => false,
    }))
}
fn seen(at: &Path) -> [Option<(std::time::SystemTime, u64)>; 2] {
    FILES.map(|f| fs::metadata(at.join(f)).ok().and_then(|m| Some((m.modified().ok()?, m.len()))))
}
fn sum(chats: &BTreeSet<String>) -> String {
    records::checksum(chats.iter().map(|s| format!("{s}\n")).collect::<String>().as_bytes())
}
fn find(path: &Path) -> Found {
    // Another program, such as a backup, can hold it for a moment.
    for _ in 0..10 {
        match fs::read(path) {
            Ok(bytes) => {
                return match serde_json::from_slice::<Stored>(&bytes) {
                    Ok(s) if s.version > 1 => Found::Newer(s.chats),
                    Ok(s) if s.sum == sum(&s.chats) => Found::Good(s.chats),
                    _ => Found::Damaged,
                };
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Found::Missing,
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    Found::Held
}
/// Beside the map's own notes, once for each start of the map. Never an ID.
fn note(at: &Path, text: &'static str) {
    static SAID: Mutex<BTreeSet<(PathBuf, &str)>> = Mutex::new(BTreeSet::new());
    if SAID.lock().unwrap_or_else(|e| e.into_inner()).insert((at.into(), text))
        && fs::create_dir_all(at).is_ok()
        && let Ok(mut f) = OpenOptions::new().create(true).append(true).open(at.join("log.txt"))
    {
        let _ = writeln!(f, "{} {text}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
}

/// A line in the log of the map, once for each start. `text` is fixed, so it can never hold a name.
pub(super) fn say(home: &Path, text: &'static str) { note(&folder(home), text) }

impl Remembered {
    /// Both files are looked at, and what either knows counts. When both are damaged, only a whole read of T3 can tell who's
    /// private, and that's what comes next: this is asked only before one, and no chat has a name until it's done. When another
    /// program holds either one, it could know more than the other, so no chat has a name until both can be read.
    pub fn load(home: &Path) -> Read<Self> {
        let at = folder(home);
        let (mut all, mut good, mut bad, mut held) = (Self { saved: true, seen: seen(&at), ..Default::default() }, 0, 0, 0);
        for f in FILES {
            match find(&at.join(f)) {
                Found::Good(ids) => {
                    // The map stopped between the two, so one of them knows more.
                    all.saved &= good == 0 || all.ids == ids;
                    all.ids.extend(ids);
                    good += 1;
                }
                Found::Missing => {}
                Found::Damaged => bad += 1,
                Found::Held => held += 1,
                Found::Newer(ids) => {
                    all.ids.extend(ids);
                    bad += 1;
                }
            }
        }
        // Earlier versions can remember a private chat after its evidence is
        // gone from T3. Merge those IDs read-only, never write to that profile.
        for f in FILES {
            match find(&at.with_file_name("PC map").join(f)) {
                Found::Good(ids) | Found::Newer(ids) => {
                    if !ids.is_subset(&all.ids) { all.saved = false }
                    all.ids.extend(ids);
                }
                Found::Held | Found::Damaged => return Err("Earlier private chat list unreadable".into()),
                Found::Missing => {}
            }
        }
        if held > 0 {
            note(&at, "Another program holds the list of private chats. No chat has a name until it can be read, and it's tried again at every read.");
            return Err("The list of private chats can't be read now".into());
        }
        if bad > 0 || good == 1 { all.saved = false }
        if bad > 0 && good == 0 {
            note(&at, "The list of private chats can't be read, and neither can its copy. It's made again from T3's records. A chat whose edits T3 has deleted since can show its name.");
        } else if bad > 0 {
            note(&at, "One of the two lists of private chats can't be read. The other one is used, and both are written again.");
        }
        Ok(all)
    }
    /// Reads both again if either has changed, so a chat that only another open map saw is private here too. What this one knows
    /// and hasn't saved yet stays.
    pub fn look(&mut self, home: &Path) -> Read<()> {
        if seen(&folder(home)) == self.seen { return Ok(()) }
        let there = Self::load(home)?;
        let ours = std::mem::replace(self, there);
        self.saved &= ours.ids.is_subset(&self.ids);
        self.ids.extend(ours.ids);
        Ok(())
    }
    /// Adds these to what's on disk, so two maps never lose each other's. Each file is whole at every moment, and one is always
    /// good while the other is written. What the other map knew comes back too.
    pub fn save(&mut self, home: &Path) {
        let at = folder(home);
        let done = (|| {
            fs::create_dir_all(&at)?;
            let start = std::time::Instant::now();
            let _held = loop {
                match system::lock(&at) {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock && start.elapsed() < Duration::from_secs(1) => std::thread::sleep(Duration::from_millis(10)),
                    held => break held?,
                }
            };
            for f in FILES { let _ = crate::sweep(&at.join(f)); }
            let mut closed = [false; 2];
            for (f, closed) in FILES.iter().zip(&mut closed) {
                match find(&at.join(f)) {
                    Found::Good(ids) => self.ids.extend(ids),
                    Found::Held => *closed = true,
                    Found::Newer(ids) => {
                        self.ids.extend(ids);
                        *closed = true;
                    }
                    Found::Missing | Found::Damaged => {}
                }
            }
            let text = serde_json::to_vec(&Stored { version: 1, sum: sum(&self.ids), chats: self.ids.clone() })?;
            // The copy first: if this stops halfway, the older list is still there.
            for (f, closed) in FILES.iter().zip(closed).rev() {
                if closed { continue }
                let part = at.join(format!("{f}.{}.part", std::process::id()));
                let written = File::create(&part).and_then(|mut file| { file.write_all(&text)?; file.sync_all() }).and_then(|_| fs::rename(&part, at.join(f)));
                if written.is_err() { let _ = fs::remove_file(&part); }
                written?;
            }
            self.seen = seen(&at);
            if closed.contains(&true) { Err(io::ErrorKind::PermissionDenied.into()) } else { Ok::<(), io::Error>(()) }
        })();
        self.saved = done.is_ok();
        if !self.saved { note(&at, "The list of private chats couldn't be saved. It's tried again at every read.") }
    }
}
