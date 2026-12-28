//! The apps that have had a microphone open, so a screen can say "mic closed" for one that's running now. A small text
//! local file with the executable name and display name on each line. It stores neither timestamps nor audio.

use std::fs;
use std::io;
use std::path::PathBuf;

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW};
use windows::core::{PWSTR, w};

use crate::Who;

/// Script runners give several unrelated apps the same executable name.
const RUNNERS: [&str; 8] = ["python.exe", "pythonw.exe", "node.exe", "ffmpeg.exe", "java.exe", "javaw.exe", "powershell.exe", "pwsh.exe"];
const MOST: usize = 300;

pub struct Record {
    at: PathBuf,
    /// The program's file name in lower case. The name is empty when only Windows' own record had it.
    apps: Vec<(String, String)>,
}

impl Record {
    /// Decision: seed a missing file from Windows' history so past apps can appear before they next open a microphone.
    /// Windows' history can be incomplete or stale, so it supplies only "has used one before".
    pub fn open(at: PathBuf) -> io::Result<Record> {
        Record::open_from(at, windows_own)
    }

    fn open_from(at: PathBuf, first: impl FnOnce() -> Vec<String>) -> io::Result<Record> {
        let text = match fs::read_to_string(&at) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let mut new = Record { at, apps: vec![] };
                for file in first() {
                    new.put(&file, "");
                }
                new.save()?;
                return Ok(new);
            }
            Err(e) => return Err(e),
        };
        let mut old = Record { at, apps: vec![] };
        for line in text.lines() {
            let (file, name) = line.split_once('\t').unwrap_or((line, ""));
            old.put(file, name);
        }
        Ok(old)
    }

    /// For when the file can't be read. It works from memory, and never writes over what's there.
    pub fn nowhere() -> Record {
        Record { at: PathBuf::new(), apps: vec![] }
    }

    pub fn at(path: PathBuf) -> io::Result<Record> {
        if path.as_os_str().is_empty() { Ok(Record::nowhere()) } else { Record::open(path) }
    }

    /// One that knows these already, and saves nothing.
    pub fn of(apps: &[Who]) -> Record {
        let mut new = Record::nowhere();
        for one in apps {
            new.put(desk_tools::program::file_name(one.program.as_deref().unwrap_or_default()), &one.name);
        }
        new
    }

    fn put(&mut self, file: &str, name: &str) -> bool {
        let file = file.trim().to_lowercase();
        if file.is_empty() || RUNNERS.contains(&file.as_str()) || self.has(&file, name) {
            return false;
        }
        // A name learned now takes the place of the empty one from Windows.
        self.apps.retain(|(f, n)| *f != file || !n.is_empty());
        self.apps.push((file, name.replace(['\t', '\r', '\n'], " ")));
        let over = self.apps.len().saturating_sub(MOST);
        self.apps.drain(..over);
        true
    }

    /// Note an app that has one open.
    pub fn add(&mut self, file: &str, name: &str) -> io::Result<()> {
        if self.put(file, name) { self.save() } else { Ok(()) }
    }

    /// Whether this file name is worth looking up.
    pub fn knows(&self, file: &str) -> bool {
        self.apps.iter().any(|(f, _)| f.eq_ignore_ascii_case(file))
    }

    /// Two apps can have the same file name, so the name has to fit too, once it's known.
    pub fn has(&self, file: &str, name: &str) -> bool {
        self.apps.iter().any(|(f, n)| f.eq_ignore_ascii_case(file) && (n.is_empty() && name.is_empty() || n == name))
    }

    pub fn fits(&self, file: &str, name: &str) -> bool {
        self.apps.iter().any(|(f, n)| f.eq_ignore_ascii_case(file) && (n.is_empty() || n == name))
    }

    fn save(&self) -> io::Result<()> {
        if self.at.as_os_str().is_empty() {
            return Ok(());
        }
        // Written beside it and then swapped in, so a crash can't leave half of one.
        let new = self.at.with_extension("new");
        fs::write(&new, self.apps.iter().map(|(file, name)| format!("{file}\t{name}\n")).collect::<String>())?;
        fs::rename(&new, &self.at)
    }
}

/// The file names in Windows' list of desktop apps that have used a microphone. Read only.
fn windows_own() -> Vec<String> {
    let mut found = vec![];
    unsafe {
        let mut key = Default::default();
        let path = w!("Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone\\NonPackaged");
        if RegOpenKeyExW(HKEY_CURRENT_USER, path, None, KEY_READ, &mut key).is_err() {
            return found;
        }
        for i in 0.. {
            let (mut name, mut length) = ([0u16; 256], 256);
            if RegEnumKeyExW(key, i, Some(PWSTR(name.as_mut_ptr())), &mut length, None, None, None, None).is_err() {
                break;
            }
            // The whole path, with # for each backslash.
            let path = String::from_utf16_lossy(&name[..length as usize]).replace('#', "\\");
            if !crate::who::in_windows(&path) {
                found.push(desk_tools::program::file_name(&path).to_string());
            }
        }
        let _ = RegCloseKey(key);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(name: &str) -> PathBuf {
        let at = std::env::temp_dir().join(format!("desk-mic-{}-{name}.txt", std::process::id()));
        let _ = fs::remove_file(&at);
        at
    }

    #[test]
    fn it_starts_from_windows_once_and_then_keeps_its_own() {
        let at = place("record");
        let mut first = Record::open_from(at.clone(), || vec!["ForumCall.exe".into(), "forumcall.exe".into(), "python.exe".into()]).unwrap();
        assert!(first.fits("FORUMCALL.EXE", "Forum Call"), "from Windows, any name fits");
        assert!(!first.knows("python.exe"));
        first.add("FieldNotes.exe", "Field Notes").unwrap();
        first.add("ForumCall.exe", "Forum Call").unwrap();
        let again = Record::open_from(at.clone(), || panic!("Windows is only asked the first time")).unwrap();
        assert_eq!(again.apps, vec![("fieldnotes.exe".to_string(), "Field Notes".to_string()), ("forumcall.exe".into(), "Forum Call".into())]);
        assert!(!again.fits("fieldnotes.exe", "Something else"), "another program with the same file name isn't it");
        fs::remove_file(at).unwrap();
    }

    #[test]
    fn a_file_that_cant_be_read_is_never_replaced() {
        let folder = place("folder");
        fs::create_dir(&folder).unwrap();
        assert!(Record::open_from(folder.clone(), Vec::new).is_err());
        fs::remove_dir(folder).unwrap();
        Record::nowhere().add("a.exe", "A").unwrap();
    }
}
