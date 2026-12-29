//! What he opens often and lately, so it moves up. It keeps a name for each thing, how often, and when, and never
//! what's in it or what he typed. It stays in the program's own folder of his, and clearing it deletes the file.
//!
//! The names are paths, and they say what he works on. So the file is locked with his Windows sign-in, by the same call
//! of Windows' that locks the key of his clipboard history: another account, another PC, or a copy of the disk can't
//! read it. A program running as him still can, as it can read the files themselves.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};
use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCryptHash, BCRYPT_HMAC_SHA256_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
use windows::core::PCWSTR;

/// The file it's kept in.
pub const FILE: &str = "search-opened.bin";
/// What it was called while it was kept in plain text. One that's found is read once, locked, and deleted.
const PLAIN: &str = "search-opened.json";
/// One that can't be read any more is kept under this name and a number, never written over.
const ASIDE: &str = "search-opened-damaged-";
/// Keeps another program's use of the same Windows call from being mistaken for ours. It isn't a secret, and install.ps1
/// has the same words, for going back to a version from before the lock.
const OURS: &[u8] = b"Rocker search: what was opened 1";

fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr().cast_mut() }
}

/// Locked for whoever is signed in. Windows never asks him anything for it.
fn lock(plain: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: both blobs point at bytes that outlive the call, and what Windows hands back is copied and then freed once.
    unsafe {
        CryptProtectData(&blob(plain), PCWSTR::null(), Some(&blob(OURS)), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).map_err(io::Error::from)?;
        let locked = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        Ok(locked)
    }
}

/// Nothing for another account, another PC, or a file that was changed.
fn unlock(locked: &[u8]) -> Option<Vec<u8>> {
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as in `lock`.
    unsafe {
        CryptUnprotectData(&blob(locked), None, Some(&blob(OURS)), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        let plain = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        Some(plain)
    }
}

/// Histories this program has deleted on its way out. One that was still being read is never written again.
static ENDED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Forget everything without the search, which may still be reading it on another thread. Only for when the program is ending: this
/// program never saves to that file again.
pub fn clear_for_good(file: &Path) -> io::Result<()> {
    // Held until they're gone, so a save on the other thread has either ended before this or doesn't start.
    let mut ended = ENDED.lock().unwrap_or_else(|e| e.into_inner());
    ended.push(file.to_owned());
    remove(file)
}

/// Every copy goes, the damaged ones too.
fn remove(file: &Path) -> io::Result<()> {
    let mut all = vec![file.to_owned(), file.with_file_name(PLAIN)];
    let folder = file.parent().and_then(|f| fs::read_dir(f).ok()).into_iter().flatten().flatten();
    all.extend(folder.filter(|f| f.file_name().to_string_lossy().starts_with(ASIDE)).map(|f| f.path()));
    let mut result = Ok(());
    for file in all {
        if let Err(e) = fs::remove_file(file) && e.kind() != io::ErrorKind::NotFound { result = Err(e); }
    }
    result
}

/// Something not opened for this long counts half as much.
const HALF: f32 = 21.0 * 86400.0;
const MOST: usize = 400;

// Keep this in the same file so Forget and uninstall remove it too. Older versions
// skip this object because it isn't a pair of numbers. Even rollback to a plain
// history leaves the random key locked.
const PICKS: &str = "picks";
const LIMIT: usize = 128;
type Tag = [u64; 2];

struct Picks {
    secret: [u8; 32],
    wrapped: Vec<u8>,
    recent: Vec<(Tag, String)>,
}

impl Picks {
    fn new() -> io::Result<Self> {
        let mut secret = [0; 32];
        // SAFETY: Windows fills the whole array with the system generator.
        unsafe { BCryptGenRandom(None, &mut secret, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok()?;
        Ok(Self { secret, wrapped: lock(&secret)?, recent: Vec::new() })
    }

    fn load(value: &Value) -> Option<Self> {
        let wrapped = serde_json::from_value::<Vec<u8>>(value.get("key")?.clone()).ok()?;
        let secret = unlock(&wrapped)?.try_into().ok()?;
        let mut recent = serde_json::from_value::<Vec<(Tag, String)>>(value.get("recent")?.clone()).ok()?;
        recent.truncate(LIMIT);
        Some(Self { secret, wrapped, recent })
    }

    fn tag(&self, typed: &str) -> Option<Tag> {
        let mut hash = [0u8; 32];
        let words = typed.trim().to_lowercase();
        // SAFETY: The key and input live through the call. SHA-256 writes 32 bytes.
        unsafe { BCryptHash(BCRYPT_HMAC_SHA256_ALG_HANDLE, Some(&self.secret), words.as_bytes(), &mut hash) }.ok().ok()?;
        Some([u64::from_le_bytes(hash[..8].try_into().ok()?), u64::from_le_bytes(hash[8..16].try_into().ok()?)])
    }

    fn remember(&mut self, typed: &str, key: &str) {
        if let Some(tag) = self.tag(typed) {
            self.recent.retain(|(t, _)| *t != tag);
            self.recent.insert(0, (tag, key.into()));
            self.recent.truncate(LIMIT);
        }
    }
}

/// There is a history, and it couldn't be read.
struct Unread {
    file: PathBuf,
    why: String,
    /// It was read, and Windows couldn't unlock it or it isn't a history. Otherwise something is holding it.
    damaged: bool,
}

/// What's kept, and whether it's from before the lock. Only no file at all means there's no history.
fn kept(file: &Path) -> Result<Option<(Value, bool)>, Unread> {
    for (path, old) in [(file.to_owned(), false), (file.with_file_name(PLAIN), true)] {
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(Unread { file: path, why: e.to_string(), damaged: false }),
        };
        let plain = if old { Some(bytes) } else { unlock(&bytes) };
        return match plain.and_then(|b| serde_json::from_slice::<Value>(&b).ok()).filter(is_ours) {
            Some(value) => Ok(Some((value, old))),
            None => Err(Unread { file: path, why: "it's damaged, or locked for someone else".into(), damaged: true }),
        };
    }
    Ok(None)
}

fn score(v: &Value) -> Option<(f32, u64)> {
    Some((v.get(0)?.as_f64()? as f32, v.get(1)?.as_u64()?))
}

/// An empty one, or one with something in it that can be used.
fn is_ours(read: &Value) -> bool {
    read.as_object().is_some_and(|all| {
        all.is_empty() || all.values().any(|v| score(v).is_some()) || all.get(PICKS).and_then(Picks::load).is_some()
    })
}

/// What happened while the history couldn't be read, to be done again on the real one. Only in memory.
enum Later {
    Picked(String, String, u64),
    Forgot(String),
}

pub struct Used {
    /// Set until the history that's there has been read, and nothing is saved meanwhile.
    unread: Option<Unread>,
    later: Vec<Later>,
    /// For the log, once.
    news: Vec<String>,
    picks: Option<Picks>,
    file: PathBuf,
    // One title per project ID. Only the first project with a given
    // title can be looked up by a version which predates IDs.
    project_titles: HashMap<String, String>,
    /// Points, and when it was last opened.
    seen: HashMap<String, (f32, u64)>,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn faded((points, last): (f32, u64), now: u64) -> f32 {
    points * 0.5f32.powf(now.saturating_sub(last) as f32 / HALF)
}

impl Used {
    pub fn load(file: PathBuf) -> Used {
        let mut used = Self::read_titles(file);
        used.give_ids();
        used
    }

    fn give_ids(&mut self) {
        for (id, title) in &self.project_titles {
            Self::give_id(&mut self.seen, &mut self.picks, title, id);
        }
    }

    pub(crate) fn read_titles(file: PathBuf) -> Used {
        let mut used = Used { file, unread: None, later: Vec::new(), news: Vec::new(), seen: HashMap::new(), picks: None, project_titles: HashMap::new() };
        match kept(&used.file) {
            Ok(found) => used.take(found),
            Err(e) => {
                used.news.push(format!("FAILED to read what was opened before, so it's tried again: {}", e.why));
                used.unread = Some(e);
            }
        }
        used
    }

    fn take(&mut self, found: Option<(Value, bool)>) {
        let Some((read, old)) = found else { return };
        self.project_titles.clear();
        self.seen = read.as_object().into_iter().flatten().filter_map(|(k, v)| {
            let score = score(v)?;
            if k.starts_with("t3:") && let Some(id) = v.get(2).and_then(Value::as_str).filter(|id| id.starts_with("t3:")) {
                self.project_titles.insert(id.to_owned(), k.clone());
            }
            Some((k.clone(), score))
        }).collect();
        self.picks = read.get(PICKS).and_then(Picks::load);
        // One from before the lock is taken over, so nothing he opened is forgotten, and no plain copy is left.
        if old && self.save().is_ok() {
            let _ = fs::remove_file(self.file.with_file_name(PLAIN));
        }
    }

    pub(crate) fn is_unread(&self) -> bool {
        self.unread.is_some()
    }

    pub(crate) fn news(&mut self) -> Vec<String> {
        std::mem::take(&mut self.news)
    }

    /// Try the history again if it couldn't be read. Quick, and it never waits. Once it can be, what was opened
    /// meanwhile goes on top of it.
    pub(crate) fn read_again(&mut self) -> io::Result<()> {
        if self.unread.is_none() { return Ok(()); }
        let changed = !self.later.is_empty();
        match kept(&self.file) {
            Err(e) => {
                self.unread = Some(e);
                return Ok(());
            }
            Ok(None) => self.later.clear(), // it's gone, so what's in memory is all there is
            Ok(found) => {
                self.take(found);
                self.give_ids();
                self.news.push("what was opened before can be read again".into());
            }
        }
        self.unread = None;
        for one in std::mem::take(&mut self.later) {
            match one {
                Later::Picked(typed, key, at) => self.count(&typed, &key, at)?,
                Later::Forgot(key) => self.drop_key(&key),
            }
        }
        // Also when what he forgot was the last of it, or it would be back after a restart.
        if changed { self.save() } else { Ok(()) }
    }

    /// Before the first save: the last chance to read it. A damaged one goes aside, and one that's held stays as it is.
    fn may_save(&mut self) -> io::Result<bool> {
        self.read_again()?;
        let Some(unread) = &self.unread else { return Ok(true) };
        if !unread.damaged { return Ok(false); }
        let to = (1..).map(|n| self.file.with_file_name(format!("{ASIDE}{n}.bin"))).find(|to| !to.exists()).unwrap_or_default();
        fs::rename(&unread.file, &to)?;
        self.news.push(format!("what was opened before can't be read, so it's kept as {} and a new list is started", to.file_name().unwrap_or_default().display()));
        self.unread = None;
        self.later.clear();
        Ok(true)
    }

    pub fn opened(&mut self, key: &str, now: u64) -> io::Result<()> {
        self.picked("", key, now)
    }

    fn give_id(seen: &mut HashMap<String, (f32, u64)>, picks: &mut Option<Picks>, old: &str, new: &str) {
        let Some(score) = seen.remove(old) else { return };
        seen.entry(new.to_owned()).or_insert(score);
        if let Some(picks) = picks {
            for (_, key) in &mut picks.recent {
                if key == old { new.clone_into(key); }
            }
        }
    }

    /// Older entries used the title. Give their weight and search preferences
    /// to the same first match the old recent list would have opened. Never
    /// apply one title to both projects, or treat a current ID as a title.
    pub(crate) fn project_ids(&mut self, projects: &[crate::t3::Project]) -> io::Result<()> {
        if projects.is_empty() || self.is_unread() { return Ok(()); }
        let ids: std::collections::HashSet<_> = projects.iter().map(|p| p.id.as_str()).collect();
        let mut titles = HashMap::new();
        let mut taken = std::collections::HashSet::new();
        for project in projects {
            if ids.contains(project.name.as_str()) || !taken.insert(&project.name) { continue; }
            let old = format!("t3:{}", project.name);
            let new = format!("t3:{}", project.id);
            Self::give_id(&mut self.seen, &mut self.picks, &old, &new);
            titles.insert(new, old);
        }
        let changed = self.seen.keys().any(|key| self.project_titles.get(key) != titles.get(key));
        self.project_titles = titles;
        if changed { self.save()?; }
        Ok(())
    }

    pub fn preferred(&self, typed: &str) -> Option<&str> {
        let picks = self.picks.as_ref()?;
        let tag = picks.tag(typed)?;
        picks.recent.iter().find(|(t, _)| *t == tag).map(|(_, k)| k.as_str())
    }

    pub fn picked(&mut self, typed: &str, key: &str, now: u64) -> io::Result<()> {
        let save = self.may_save();
        if self.is_unread() {
            self.do_later(Later::Picked(typed.into(), key.into(), now));
        }
        self.count(typed, key, now)?;
        if save? { self.save() } else { Ok(()) }
    }

    fn count(&mut self, typed: &str, key: &str, now: u64) -> io::Result<()> {
        let was = self.seen.get(key).map_or(0.0, |s| faded(*s, now));
        self.seen.insert(key.into(), (was + 1.0, now));
        if self.seen.len() > MOST {
            let least = self.seen.iter().min_by(|a, b| faded(*a.1, now).total_cmp(&faded(*b.1, now))).map(|(k, _)| k.clone());
            least.and_then(|k| self.seen.remove(&k));
        }
        if !typed.trim().is_empty() {
            if self.picks.is_none() {
                self.picks = Some(Picks::new()?);
            }
            if let Some(picks) = &mut self.picks {
                picks.remember(typed, key);
            }
        }
        if let Some(picks) = &mut self.picks {
            picks.recent.retain(|(_, k)| self.seen.contains_key(k));
        }
        Ok(())
    }

    fn save(&self) -> io::Result<()> {
        let ended = ENDED.lock().unwrap_or_else(|e| e.into_inner());
        if ended.contains(&self.file) { return Ok(()); }
        // Keep the score and the pick keyed by title on disk. Older versions
        // read the first two fields and ignore the ID. Store each score once.
        let title = |key: &String| self.project_titles.get(key).filter(|name| !self.seen.contains_key(*name));
        let mut all: serde_json::Map<String, Value> = self.seen.iter().map(|(k, (p, t))| match title(k) {
            Some(name) => (name.clone(), json!([p, t, k])),
            None => (k.clone(), json!([p, t])),
        }).collect();
        if let Some(picks) = &self.picks {
            let recent: Vec<_> = picks.recent.iter().map(|(tag, k)| (tag, title(k).unwrap_or(k))).collect();
            all.insert(PICKS.into(), json!({"key": picks.wrapped, "recent": recent}));
        }
        let part = self.file.with_extension("part");
        fs::write(&part, lock(Value::Object(all).to_string().as_bytes())?)?;
        fs::rename(&part, &self.file)
    }

    pub fn forget(&mut self, key: &str) {
        let _ = self.read_again();
        if self.is_unread() {
            self.do_later(Later::Forgot(key.into()));
            self.drop_key(key);
        } else if self.seen.contains_key(key) {
            self.drop_key(key);
            let _ = self.save(); // it's tried again the next time something is opened
        }
    }

    fn do_later(&mut self, what: Later) {
        if self.later.len() >= MOST { self.later.remove(0); }
        self.later.push(what);
    }

    fn drop_key(&mut self, key: &str) {
        self.seen.remove(key);
        if let Some(picks) = &mut self.picks {
            picks.recent.retain(|(_, k)| k != key);
        }
    }

    /// Every copy goes, the damaged ones too.
    pub fn clear(&mut self) -> io::Result<()> {
        self.seen.clear();
        self.picks = None;
        self.later.clear();
        let result = remove(&self.file);
        if result.is_ok() { self.unread = None; }
        result
    }

    /// How far it moves up: up to 24 for something opened a lot, and a little more on the same day.
    pub fn boost(&self, key: &str, now: u64) -> f32 {
        self.seen.get(key).map_or(0.0, |s| {
            let lately = if now.saturating_sub(s.1) < 86400 { 4.0 } else { 0.0 };
            20.0 * (1.0 - (-faded(*s, now) / 2.5).exp()) + lately
        })
    }

    /// The files and folders that were opened, as paths.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.seen.keys().filter_map(|k| k.strip_prefix("file:"))
    }

    pub fn has_files(&self) -> bool {
        self.files().next().is_some()
    }

    /// Everything opened, the ones he's likeliest to want first.
    pub fn best(&self, now: u64) -> Vec<&str> {
        let mut all: Vec<_> = self.seen.keys().map(|k| (self.boost(k, now), k.as_str())).collect();
        all.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(b.1)));
        all.into_iter().map(|a| a.1).collect()
    }

    pub fn recent(&self) -> Vec<(&str, u64)> {
        let mut entries: Vec<_> = self.seen.iter().map(|(key, (_, at))| (key.as_str(), *at)).collect();
        entries.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        entries
    }

    pub fn last(&self, key: &str) -> u64 {
        self.seen.get(key).map_or(0, |(_, time)| *time)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_is_absent_even_after_unlocking_and_the_list_is_bounded() {
        let folder = std::env::temp_dir().join(format!("desk-search-picks-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let file = folder.join(FILE);
        let mut u = Used::load(file.clone());
        u.picked("Juniper", "app:one", now()).unwrap();
        let plain = unlock(&fs::read(&file).unwrap()).unwrap();
        assert!(!String::from_utf8(plain).unwrap().to_lowercase().contains("juniper"));
        let mut u = Used::load(file.clone());
        assert_eq!(u.preferred(" juniper "), Some("app:one"));
        assert_eq!(u.preferred("junip"), None);
        let p = u.picks.as_mut().unwrap();
        for i in 0..LIMIT { p.remember(&i.to_string(), "app:one"); }
        assert_eq!(p.recent.len(), LIMIT);
        assert_eq!(u.preferred("juniper"), None);
        u.forget("app:one");
        assert!(Used::load(file).preferred("1").is_none());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn often_and_lately_moves_up_and_it_can_be_cleared() {
        let folder = std::env::temp_dir().join(format!("desk-search-used-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join(FILE);
        let (day, start) = (86400, 1_800_000_000);
        let mut u = Used::load(file.clone());
        for d in 0..6 {
            u.opened("app:often", start + d * day).unwrap();
        }
        u.opened("app:once", start + 5 * day).unwrap();
        let now = start + 6 * day;
        assert!(u.boost("app:often", now) > u.boost("app:once", now) && u.boost("app:once", now) > 0.0);
        assert_eq!(u.boost("app:never", now), 0.0);
        assert!(u.boost("app:often", now + 200 * day) < 1.0, "it fades");
        let mut back = Used::load(file.clone());
        assert_eq!(back.best(now), ["app:often", "app:once"]);
        back.clear().unwrap();
        assert!(!file.exists() && back.best(now).is_empty());
        back.clear().unwrap();
        fs::write(&file, "not locked by us").unwrap();
        assert!(Used::load(file.clone()).best(now).is_empty());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_opened_path_is_not_readable_in_the_saved_file() {
        let folder = std::env::temp_dir().join(format!("desk-search-locked-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join(FILE);
        let mut u = Used::load(file.clone());
        u.opened(r"file:C:\Demo\Fixture Reader\Reference\meeting notes.docx", 1_800_000_000).unwrap();
        let kept = fs::read(&file).unwrap();
        let readable = |bytes: &[u8], words: &str| bytes.windows(words.len()).any(|w| w == words.as_bytes());
        assert!(!readable(&kept, "meeting") && !readable(&kept, "Reference") && !readable(&kept, "file:"), "the path is in the file in plain text");
        assert_eq!(Used::load(file.clone()).files().collect::<Vec<_>>(), [r"C:\Demo\Fixture Reader\Reference\meeting notes.docx"], "the stored path can still be recovered");
        // One changed byte, and Windows gives nothing back. It starts empty and doesn't stop the search.
        let mut changed = kept.clone();
        *changed.last_mut().unwrap() ^= 1;
        fs::write(&file, &changed).unwrap();
        assert!(Used::load(file.clone()).best(1_800_000_000).is_empty());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn an_object_that_is_no_history_is_kept_aside_and_an_empty_one_is_just_empty() {
        let folder = std::env::temp_dir().join(format!("desk-search-not-ours-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (file, aside) = (folder.join(FILE), |n: u32| folder.join(format!("{ASIDE}{n}.bin")));
        for (n, text) in [(1, r#"{"not_history":"bad"}"#), (2, r#"{"app:Paint":["1",2],"picks":{"key":[1],"recent":[]}}"#), (3, "[]")] {
            let bytes = lock(text.as_bytes()).unwrap();
            fs::write(&file, &bytes).unwrap();
            let mut u = Used::load(file.clone());
            assert!(u.is_unread() && u.best(now()).is_empty(), "{text}");
            u.opened("app:Paint", now()).unwrap();
            assert_eq!(fs::read(aside(n)).unwrap(), bytes, "{text}");
            assert_eq!(Used::load(file.clone()).best(now()), ["app:Paint"], "{text}");
        }
        fs::write(&file, lock(b"{}").unwrap()).unwrap();
        let mut u = Used::load(file.clone());
        assert!(!u.is_unread());
        u.picked("paint", "app:Paint", now()).unwrap();
        // Forgetting the last one leaves only the key his searches are kept under, and that's still ours.
        u.forget("app:Paint");
        assert!(!Used::load(file).is_unread() && !aside(4).exists());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_from_before_the_lock_is_taken_over_and_no_plain_copy_is_left() {
        let folder = std::env::temp_dir().join(format!("desk-search-before-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let plain = folder.join(PLAIN);
        fs::write(&plain, r#"{"file:C:\\old\\notes.txt":[3.0,1800000000],"app:Paint":[1.0,1800000000]}"#).unwrap();
        let u = Used::load(folder.join(FILE));
        assert_eq!(u.best(1_800_000_000), [r"file:C:\old\notes.txt", "app:Paint"]);
        assert!(!plain.exists(), "the plain file is still there");
        assert_eq!(Used::load(folder.join(FILE)).best(1_800_000_000), [r"file:C:\old\notes.txt", "app:Paint"], "and it's read back from the locked one");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn one_still_being_read_doesnt_come_back_after_its_cleared_for_good() {
        let folder = std::env::temp_dir().join(format!("desk-search-ended-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (file, other) = (folder.join(FILE), folder.join("other").join(FILE));
        Used::load(file.clone()).opened("app:Paint", now()).unwrap();
        fs::write(folder.join(PLAIN), r#"{"app:Paint":[3.0,1800000000]}"#).unwrap();
        fs::write(folder.join(format!("{ASIDE}1.bin")), "old").unwrap();
        // The search on the other thread has read it by now.
        let mut late = Used::load(file.clone());
        clear_for_good(&file).unwrap();
        late.opened("app:Paint", now()).unwrap();
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0, "something he asked to forget is still there");
        // Only that history has ended.
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        Used::load(other.clone()).opened("app:Paint", now()).unwrap();
        assert!(other.exists());
        // One that can't be deleted is said, and nothing waits for it.
        let held = folder.join("held");
        fs::create_dir_all(held.join(FILE)).unwrap();
        assert!(clear_for_good(&held.join(FILE)).is_err());
        fs::remove_dir_all(folder).unwrap();
    }

    /// What the lock costs when the search starts, and each time something is opened. Run with --ignored --nocapture.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn what_the_lock_costs() {
        let folder = std::env::temp_dir().join(format!("desk-search-cost-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let mut u = Used::load(folder.join(FILE));
        for n in 0..MOST {
            u.seen.insert(format!(r"file:C:\Demo\Reader\Workshop\sample-kit\src\file-number-{n}.rs"), (2.5, 1_800_000_000));
        }
        u.save().unwrap();
        let json = serde_json::to_vec(&u.seen.iter().map(|(k, (p, t))| (k.clone(), json!([p, t]))).collect::<serde_json::Map<String, Value>>()).unwrap();
        fs::write(folder.join("plain.json"), &json).unwrap();
        let time = |what: &dyn Fn()| {
            let mut all: Vec<_> = (0..40).map(|_| { let t = std::time::Instant::now(); what(); t.elapsed().as_secs_f64() * 1000.0 }).collect();
            all.sort_by(f64::total_cmp);
            (all[0], all[20], all[39])
        };
        let first = { let t = std::time::Instant::now(); let _ = Used::load(folder.join(FILE)); t.elapsed().as_secs_f64() * 1000.0 };
        let locked = time(&|| drop(Used::load(folder.join(FILE))));
        let plain = time(&|| drop(fs::read(folder.join("plain.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok())));
        let saved = time(&|| u.save().unwrap());
        let before = time(&|| fs::write(folder.join("plain.part"), &json).and_then(|_| fs::rename(folder.join("plain.part"), folder.join("plain.json"))).unwrap());
        println!("{MOST} things, {} bytes plain, {} bytes locked", json.len(), fs::metadata(folder.join(FILE)).unwrap().len());
        println!("the first load in this process: {first:.2} ms");
        println!("load, locked:  fastest {:.2} ms, middle {:.2} ms, slowest {:.2} ms", locked.0, locked.1, locked.2);
        println!("load, plain:   fastest {:.2} ms, middle {:.2} ms, slowest {:.2} ms", plain.0, plain.1, plain.2);
        println!("save, locked:  fastest {:.2} ms, middle {:.2} ms, slowest {:.2} ms", saved.0, saved.1, saved.2);
        println!("save, plain:   fastest {:.2} ms, middle {:.2} ms, slowest {:.2} ms", before.0, before.1, before.2);
        fs::remove_dir_all(folder).unwrap();
    }
}
