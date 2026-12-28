//! What he opens often and lately, so it moves up. It keeps a name for each thing, how often, and when, and never
//! what's in it or what he typed. It stays in the program's own folder of his, and clearing it deletes the file.
//!
//! The names are paths, and they say what he works on. So the file is locked with his Windows sign-in, by the same call
//! of Windows' that locks the key of his clipboard history: another account, another PC, or a copy of the disk can't
//! read it. A program running as him still can, as it can read the files themselves.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;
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

pub struct Used {
    picks: Option<Picks>,
    file: PathBuf,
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
        // One from before the lock is taken over, so nothing he opened is forgotten, and no plain copy is left.
        let plain = file.with_file_name(PLAIN);
        let (bytes, old) = match fs::read(&file) {
            Ok(locked) => (unlock(&locked), false),
            Err(_) => (fs::read(&plain).ok(), true),
        };
        let read = bytes.and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        let seen = read.as_ref().and_then(Value::as_object).into_iter().flatten();
        let seen = seen.filter_map(|(k, v)| Some((k.clone(), (v.get(0)?.as_f64()? as f32, v.get(1)?.as_u64()?)))).collect();
        let picks = read.as_ref().and_then(|v| v.get(PICKS)).and_then(Picks::load);
        let used = Used { file, seen, picks };
        if old && plain.exists() && used.save().is_ok() {
            let _ = fs::remove_file(&plain);
        }
        used
    }

    pub fn opened(&mut self, key: &str, now: u64) -> io::Result<()> {
        self.picked("", key, now)
    }

    pub fn preferred(&self, typed: &str) -> Option<&str> {
        let picks = self.picks.as_ref()?;
        let tag = picks.tag(typed)?;
        picks.recent.iter().find(|(t, _)| *t == tag).map(|(_, k)| k.as_str())
    }

    pub fn picked(&mut self, typed: &str, key: &str, now: u64) -> io::Result<()> {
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
        self.save()
    }

    fn save(&self) -> io::Result<()> {
        let mut all: serde_json::Map<String, Value> = self.seen.iter().map(|(k, (p, t))| (k.clone(), json!([p, t]))).collect();
        if let Some(picks) = &self.picks {
            all.insert(PICKS.into(), json!({"key": picks.wrapped, "recent": picks.recent}));
        }
        let part = self.file.with_extension("part");
        fs::write(&part, lock(Value::Object(all).to_string().as_bytes())?)?;
        fs::rename(&part, &self.file)
    }

    pub fn forget(&mut self, key: &str) {
        if self.seen.remove(key).is_some() {
            if let Some(picks) = &mut self.picks {
                picks.recent.retain(|(_, k)| k != key);
            }
            let _ = self.save(); // it's tried again the next time something is opened
        }
    }

    pub fn clear(&mut self) -> io::Result<()> {
        self.seen.clear();
        self.picks = None;
        match fs::remove_file(&self.file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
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
