//! What's installed, from the list each installer writes itself into. It's the same list Windows' own page reads.

use std::path::Path;

use super::reg::{Pc, one};

const LIST: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
const LIST_32: &str = "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall";

/// One entry, as its installer wrote it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    /// Where it is in the list, which is also how to tell when it's gone.
    pub id: String,
    pub name: String,
    pub bytes: Option<u64>,
    /// The folder it's in, when that's its own and no one else's. Lower case, with no slash at the end.
    pub folder: Option<String>,
    /// Its picture: a file, and which one in it.
    pub icon: Option<(String, i32)>,
    pub uninstall: Option<String>,
}

/// Every entry that Windows' own page would show.
pub fn read(pc: &Pc) -> Vec<Entry> {
    let mut found: Vec<Entry> = vec![];
    for (hive, who, path) in [(&pc.everyone, "all", LIST), (&pc.everyone, "all32", LIST_32), (&pc.him, "him", LIST)] {
        let Some(list) = hive.open(path) else { continue };
        for key in list.keys() {
            let Some(values) = list.inside(&key).map(|k| k.values()) else { continue };
            let text = |name: &str| one(&values, name).map(|v| v.text().trim().to_string()).filter(|t| !t.is_empty());
            let number = |name: &str| one(&values, name).and_then(|v| v.number());
            // These are how an installer says "don't list this": part of something else, or part of Windows.
            if number("SystemComponent") == Some(1) || text("ParentKeyName").is_some() {
                continue;
            }
            let Some(name) = text("DisplayName") else { continue };
            // A Windows Installer entry's own command often opens "change", so the plain way to remove it is asked for.
            let uninstall = match number("WindowsInstaller") {
                Some(1) if key.starts_with('{') => Some(format!("MsiExec.exe /X{key}")),
                _ => text("UninstallString"),
            };
            let icon = text("DisplayIcon").map(|t| file_and_number(&t));
            let program = |command: &Option<String>| command.as_deref().and_then(super::program_in);
            let beside = |file: String| Path::new(&file).parent().map(|p| p.to_string_lossy().into_owned());
            let folder = text("InstallLocation")
                .map(|t| t.trim_matches('"').to_string())
                .and_then(|t| own_folder(&t))
                .or_else(|| icon.as_ref().filter(|(f, _)| f.to_lowercase().ends_with(".exe")).and_then(|(f, _)| own_folder(&beside(f.clone())?)))
                .or_else(|| own_folder(&beside(program(&uninstall)?)?));
            found.push(Entry { id: format!("{who}\\{key}"), name, bytes: number("EstimatedSize").filter(|kb| *kb > 0).map(|kb| kb as u64 * 1024), folder, icon, uninstall });
        }
    }
    found
}

/// `C:\App\app.exe,3` as the file and the 3.
fn file_and_number(text: &str) -> (String, i32) {
    let (file, number) = match text.rsplit_once(',') {
        Some((file, n)) if n.trim().parse::<i32>().is_ok() => (file, n.trim().parse().unwrap_or(0)),
        _ => (text, 0),
    };
    (super::expand(file.trim().trim_matches('"')), number)
}

/// A folder that holds only one app. One that many share, such as Program Files, would call them all the same app.
pub fn own_folder(folder: &str) -> Option<String> {
    let folder = super::expand(folder).to_lowercase().replace('/', "\\");
    let mut folder = folder.trim().trim_end_matches('\\');
    // A folder for one version holds only some of it, and is gone after the next update.
    while let Some((before, _)) = folder.rsplit_once('\\').filter(|(_, last)| is_version(last)) {
        folder = before;
    }
    let parts: Vec<&str> = folder.split('\\').collect();
    let last = *parts.last()?;
    let shared = ["program files", "program files (x86)", "programdata", "programs", "common files", "local", "roaming", "locallow", "appdata", "windowsapps", "temp", "downloads", "desktop", "documents", "games", "epic games", "common"];
    let odd = ["package cache", "installer", "installshield installation information", "windows", "system32", "$recycle.bin"];
    let own = parts.len() >= 2 && folder.get(1..2) == Some(":") && !shared.contains(&last) && !parts.iter().any(|p| odd.contains(p)) && !(parts.len() == 3 && parts[1] == "users");
    own.then(|| folder.to_string())
}

/// Whether a folder is named after an app. It's how to tell whose it is when two say it's theirs.
pub fn is_named(folder: &str, name: &str) -> bool {
    let letters = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let last = letters(folder.rsplit('\\').next().unwrap_or(folder));
    !last.is_empty() && last == letters(name)
}

/// Dependencies that other apps may need to work.
///
/// Decision: retain the approved dependency filter and use specific matching terms to avoid hiding standalone apps.
const PARTS: [&str; 42] = [
    "Redistributable", "Software Development Kit", "Chipset", "Runtime", "SDK", "Framework", "Targeting", "PhysX", "GameInput", "CLR Types", "LocalDB", "Update Health", "Web Deploy", "IIS ", "Management Engine", "Serial IO", "Wireless Bluetooth", "Level Zero", "AddOn",
    "Maintenance", "vs_CoreEditor", "Compatibility", "Python Launcher", "Genuine", "Epic Online", "Elytra", "Xbox Service", "Mobile Device", "RGB DRAM", "Visual Studio Installer", "Graphics Software", "FFmpeg", "restic", "Drive CLI", "Python 3", "Node.js", "Rustup",
    "Update Helper", "Language Pack", "Click-to-Run", "Additional Runtime", "Minimum Runtime",
];

pub fn is_part(name: &str) -> bool {
    let driver = name.contains("Driver") && !name.contains("Driver & Support");
    driver || name == "Git" || PARTS.iter().any(|p| name.contains(p))
}

/// The display name without version or processor architecture.
pub fn plain(name: &str) -> String {
    let mut name: String = name.chars().filter(|c| !matches!(c, '\u{2122}' | '\u{ae}' | '\u{a9}')).collect();
    // What's in brackets at the end is a version, a processor, or a language. "(Classic)" and the like stay.
    while let Some((before, inside)) = name.trim_end().strip_suffix(')').and_then(|n| n.rsplit_once('(')) {
        let low = inside.to_lowercase();
        let extra = ["x64", "x86", "64-bit", "32-bit", "64 bit", "arm64", "user", "remove only", "preview", "beta", "machine"];
        if before.trim().is_empty() || !(extra.iter().any(|e| low.contains(e)) || is_version(&low)) {
            break;
        }
        name = before.trim_end().to_string();
    }
    loop {
        let Some((before, last)) = name.trim_end().rsplit_once(' ') else { break };
        let low = last.to_lowercase();
        if before.trim().is_empty() || !(is_version(&low) || ["x64", "x86", "64-bit", "version", "-", "(x64)", "(preview)", "(beta)"].contains(&low.as_str())) {
            break;
        }
        name = before.trim_end().to_string();
    }
    for (long, short) in [("Mozilla Firefox", "Firefox"), ("Microsoft OneDrive", "OneDrive"), ("Microsoft Visual Studio Code", "Visual Studio Code")] {
        if name == long {
            return short.into();
        }
    }
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// "1.2.3" and "v2.0", but not "27", which can be part of a game's name.
fn is_version(word: &str) -> bool {
    let word = word.strip_prefix('v').unwrap_or(word);
    word.contains('.') && word.starts_with(|c: char| c.is_ascii_digit()) && word.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_the_way_he_would_say_them() {
        for (long, short) in [
            ("Mozilla Firefox (x64 en-US)", "Firefox"),
            ("Paint Box version 6.7.3", "Paint Box"),
            ("Some App 11.0.9.585", "Some App"),
            ("Zipper 7.30 (x64)", "Zipper"),
            ("Drive Tool x64 1.5.6.5", "Drive Tool"),
            ("Football\u{2122} 27", "Football 27"),
            ("Studio Community 2026", "Studio Community 2026"),
            ("Mail (Classic)", "Mail (Classic)"),
            ("Kit (Preview) x64", "Kit"),
            ("7.5", "7.5"),
        ] {
            assert_eq!(plain(long), short);
        }
    }

    #[test]
    fn a_shared_folder_is_never_one_apps_own() {
        for shared in ["C:\\", "C:\\Program Files", "C:\\Program Files (x86)\\", "C:\\Users\\Public", "C:\\Users\\Public\\AppData\\Local\\Programs", "C:\\ProgramData\\Package Cache\\{1}", "C:\\Windows\\Installer\\{1}", "", "app.exe"] {
            assert_eq!(own_folder(shared), None, "{shared}");
        }
        assert_eq!(own_folder("C:/Program Files/Some App/").as_deref(), Some("c:\\program files\\some app"));
        assert_eq!(own_folder("D:\\Play").as_deref(), Some("d:\\play"));
        assert_eq!(own_folder("C:\\Local\\Cloud\\26.218.1108.0006").as_deref(), Some("c:\\local\\cloud"));
        assert_eq!(own_folder("C:\\Program Files\\1.2.3"), None);
        assert!(is_named("c:\\shops\\paint-box", "Paint Box") && !is_named("c:\\shops\\paint-box", "Paint"));
    }

    #[test]
    fn parts_are_told_from_apps() {
        for part in ["Microsoft Visual C++ 2015-2022 Redistributable (x64)", "Windows Software Development Kit", "Some Graphics Driver 5.1", "Git", "Python 3.13.1 (64-bit)"] {
            assert!(is_part(part), "{part}");
        }
        for app in ["GitHub Desktop", "Driver & Support Assistant", "Music player", "Studio Community 2026"] {
            assert!(!is_part(app), "{app}");
        }
        assert_eq!(file_and_number("\"C:\\A\\a.exe\",-3"), ("C:\\A\\a.exe".into(), -3));
        assert_eq!(file_and_number("C:\\A, B\\a.ico"), ("C:\\A, B\\a.ico".into(), 0));
    }
}
