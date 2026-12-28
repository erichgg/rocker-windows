//! The executable paths approved in Apps → Background priority.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, Prefix};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

const FILE: &str = "background-priority.json";
const MAX_RULES: usize = 128;
const MAX_BYTES: u64 = 256 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub struct Rule {
    pub path: String,
    pub enabled: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Rules {
    pub programs: Vec<Rule>,
}

impl Rules {
    pub fn load(home: &Path) -> Result<Self, String> {
        let mut text = Vec::new();
        match File::open(home.join(FILE)) {
            Ok(file) => file.take(MAX_BYTES + 1).read_to_end(&mut text).map_err(|e| format!("Couldn’t read background rules: {e}"))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("Couldn’t read background rules: {e}")),
        };
        if text.len() as u64 > MAX_BYTES {
            return Err("The background rules file is too large.".into());
        }
        let mut rules: Self = serde_json::from_slice(&text).map_err(|e| format!("Couldn’t read background rules: {e}"))?;
        if rules.programs.len() > MAX_RULES {
            return Err("There are too many background rules.".into());
        }
        if rules.programs.iter().any(|r| !local_exe(&r.path)) {
            return Err("A background rule has an invalid program path.".into());
        }
        rules.programs.sort_by_cached_key(|r| r.path.to_ascii_lowercase());
        if rules.programs.windows(2).any(|r| r[0].matches(&r[1].path)) {
            return Err("Background rules contain duplicate program paths.".into());
        }
        Ok(rules)
    }

    pub fn save(&self, home: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        if self.programs.len() > MAX_RULES || text.len() as u64 >= MAX_BYTES {
            return Err("There’s no room for another background rule.".into());
        }
        let temp = home.join(format!("{FILE}.{}.tmp", std::process::id()));
        let result = File::options().write(true).create_new(true).open(&temp).and_then(|mut f| {
            let saved = f.write_all(text.as_bytes()).and_then(|()| f.write_all(b"\n")).and_then(|()| f.sync_all());
            drop(f);
            let moved = saved.and_then(|()| fs::rename(&temp, home.join(FILE)));
            if moved.is_err() {
                let _ = fs::remove_file(&temp);
            }
            moved
        });
        result.map_err(|e| format!("Couldn’t save background rules: {e}"))
    }
}

impl Rule {
    pub fn matches(&self, path: &str) -> bool {
        self.path.eq_ignore_ascii_case(path)
    }

    pub fn name(&self) -> &str {
        Path::new(&self.path).file_name().and_then(|s| s.to_str()).unwrap_or(&self.path)
    }
}

pub fn local_path(path: &str) -> bool {
    let mut parts = Path::new(path).components();
    let drive = matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)));
    let rooted = parts.next() == Some(Component::RootDir);
    drive && rooted && parts.all(|part| matches!(part, Component::Normal(_)))
        && !path.chars().any(|c| c.is_control() || matches!(c, '*' | '?' | '"' | '|' | '<' | '>'))
        && !path.get(2..).unwrap_or("").contains(':')
}

fn local_exe(path: &str) -> bool {
    local_path(path) && Path::new(path).extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

/// Store canonical local paths, resolving a shortcut through a junction before it can be approved.
pub fn program(text: &str) -> Result<String, String> {
    if !local_exe(text) {
        return Err("Enter the full path to a local .exe file.".into());
    }
    let path = canonical_local(text)?;
    if !local_exe(&path) || !Path::new(&path).is_file() {
        return Err("Choose an executable file.".into());
    }
    Ok(path)
}

pub fn canonical_local(text: &str) -> Result<String, String> {
    if !local_path(text) {
        return Err("Enter a full local path.".into());
    }
    let path = fs::canonicalize(text).map_err(|e| format!("Couldn’t find the path: {e}"))?;
    let path = path.to_str().ok_or("Windows couldn’t read the program path as text.")?;
    let path = path.strip_prefix("\\\\?\\").unwrap_or(path);
    if !local_path(path) {
        return Err("Choose a path on a local drive.".into());
    }
    Ok(path.to_owned())
}

pub const UTILITIES: &[&str] = &["robocopy.exe", "sort.exe", "find.exe", "findstr.exe"];

pub fn system_dir() -> Option<String> {
    let mut dir = [0u16; 260];
    // SAFETY: the buffer is writable and its capacity is supplied in UTF-16 units.
    let size = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
    (size > 0 && size < dir.len()).then(|| String::from_utf16(&dir[..size]).ok()).flatten()
}

/// A same-named copy or a script interpreter does not establish batch intent.
pub fn supported(path: &str, system: &str) -> bool {
    UTILITIES.iter().any(|name| path.eq_ignore_ascii_case(&format!("{system}\\{name}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_absolute_local_exe_paths_only() {
        assert!(local_exe(r"C:\Tools\Asset Pack\assetpack.EXE"));
        for path in [r"assetpack.exe", r"C:assetpack.exe", r"\\server\share\assetpack.exe", r"C:\Tools\..\assetpack.exe",
            r"\\?\C:\Tools\assetpack.exe", r"C:\assetpack.dll", r"C:\Tools\assetpack.exe:stream.exe"] {
            assert!(!local_exe(path), "{path}");
        }
    }

    #[test]
    fn identifies_system_utilities_by_full_path() {
        let system = r"C:\WINDOWS\SYSTEM32";
        assert!(supported(r"c:\Windows\System32\sort.exe", system));
        assert!(!supported(r"C:\Tools\sort.exe", system));
        assert!(!supported(r"C:\Windows\System32\cmd.exe", system));
        assert!(!supported(r"C:\Windows\SysWOW64\sort.exe", system));
    }

    #[test]
    fn saves_rules_atomically_in_a_fixture_and_rejects_duplicates() {
        let folder = std::env::temp_dir().join(format!("solaccept-priority-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let mut rules = Rules::default();
        assert!(Rules::load(&folder).unwrap().programs.is_empty());
        let sort = r"C:\Windows\System32\sort.exe";
        rules.programs.push(Rule { path: sort.into(), enabled: false });
        rules.save(&folder).unwrap();
        assert!(!Rules::load(&folder).unwrap().programs[0].enabled);
        rules.programs[0].enabled = true;
        rules.save(&folder).unwrap();
        assert!(Rules::load(&folder).unwrap().programs[0].enabled);
        rules.programs.push(Rule { path: sort.to_ascii_uppercase(), enabled: true });
        rules.save(&folder).unwrap();
        assert!(Rules::load(&folder).err().unwrap().contains("duplicate"));
        rules.programs = vec![Rule { path: "bad".into(), enabled: true }];
        fs::write(folder.join(FILE), serde_json::to_vec(&rules).unwrap()).unwrap();
        assert_eq!(Rules::load(&folder).err().unwrap(), "A background rule has an invalid program path.");
        rules.programs.resize(MAX_RULES + 1, rules.programs[0].clone());
        fs::write(folder.join(FILE), serde_json::to_vec(&rules).unwrap()).unwrap();
        assert_eq!(Rules::load(&folder).err().unwrap(), "There are too many background rules.");
        fs::write(folder.join(FILE), vec![0xff; MAX_BYTES as usize + 1]).unwrap();
        assert_eq!(Rules::load(&folder).err().unwrap(), "The background rules file is too large.");
        fs::remove_file(folder.join(FILE)).unwrap();
        fs::remove_dir(folder).unwrap();
    }
}
