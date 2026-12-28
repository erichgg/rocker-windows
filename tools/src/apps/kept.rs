//! The three things Windows is slow to tell: the Start menu's list, the scheduled tasks, and what each shortcut opens.
//! Together they can take a second. The last answer is kept in a file, so the page opens on it at once, and Windows is
//! asked again behind it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::thread;

use super::menu::{self, Item};
use super::starts::{self, How, Start};
use super::with_com;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Slow {
    pub items: Vec<Item>,
    /// Each Store family's folder. A part of Windows has none.
    pub packages: HashMap<String, String>,
    pub tasks: Vec<Start>,
    /// What each shortcut opens, both in lower case.
    pub links: HashMap<String, String>,
}

/// The first line says which shape the file is, and the last that all of it is there.
const FIRST: &str = "desk control: what the apps page was last told, 1";
const LAST: &str = "all of it";

/// Beside the note of what was running.
pub fn file(notes: &Path) -> PathBuf {
    notes.with_extension("kept")
}

impl Slow {
    /// Ask Windows. What couldn't be read stays as it was in `before`, and is said in the second part. Reads only.
    pub fn read(shortcuts: &[String], before: &Slow) -> (Slow, Vec<String>) {
        let mut wrong = vec![];
        let (menu, tasks, links) = thread::scope(|s| {
            let menu = s.spawn(|| {
                with_com(|| {
                    menu::read().map(|items| {
                        let mut packages = HashMap::new();
                        for family in items.iter().filter_map(|i| i.family()) {
                            let key = family.to_lowercase();
                            if !packages.contains_key(&key)
                                && let Some(folder) = menu::package_folder(family)
                            {
                                packages.insert(key, folder);
                            }
                        }
                        (items, packages)
                    })
                })
            });
            let tasks = s.spawn(|| with_com(starts::tasks));
            let links = with_com(|| shortcuts.iter().filter_map(|l| Some((l.clone(), starts::target(Path::new(l))?.to_lowercase()))).collect());
            (menu.join(), tasks.join(), links)
        });
        let (items, packages) = match menu {
            Ok(Ok(both)) => both,
            e => {
                wrong.push(format!("the Start menu's list can't be read: {}", e.map_or("it stopped".into(), |e| e.map_or_else(|e| e.to_string(), |_| String::new()))));
                (before.items.clone(), before.packages.clone())
            }
        };
        let tasks = match tasks {
            Ok(Ok(tasks)) => tasks,
            e => {
                wrong.push(format!("the scheduled tasks can't be read: {}", e.map_or("it stopped".into(), |e| e.map_or_else(|e| e.to_string(), |_| String::new()))));
                before.tasks.clone()
            }
        };
        (Slow { items, packages, tasks, links }, wrong)
    }

    /// None when there's no file yet, or it isn't whole.
    pub fn open(file: &Path) -> Option<Slow> {
        let text = std::fs::read_to_string(file).ok()?;
        let mut lines = text.lines();
        if lines.next() != Some(FIRST) || lines.next_back() != Some(LAST) {
            return None;
        }
        let some = |t: &str| (!t.is_empty()).then(|| t.to_string());
        let mut slow = Slow::default();
        for line in lines {
            match line.split('\t').collect::<Vec<_>>()[..] {
                ["item", name, id, program] => slow.items.push(Item { name: name.into(), id: id.into(), program: some(program) }),
                ["package", family, folder] => drop(slow.packages.insert(family.into(), folder.into())),
                ["task", entry, path, on, program] => slow.tasks.push(Start { entry: entry.into(), how: How::Task(path.into()), on: on == "on", program: some(program) }),
                ["link", from, to] => drop(slow.links.insert(from.into(), to.into())),
                _ => return None,
            }
        }
        Some(slow)
    }

    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        let mut text = format!("{FIRST}\n");
        let mut line = |parts: &[&str]| {
            // A name with one of these in it would break the file, and no path can have one.
            let parts: Vec<String> = parts.iter().map(|p| p.replace(['\t', '\n', '\r'], " ")).collect();
            text += &(parts.join("\t") + "\n");
        };
        for i in &self.items {
            line(&["item", &i.name, &i.id, i.program.as_deref().unwrap_or("")]);
        }
        self.packages.iter().for_each(|(family, folder)| line(&["package", family, folder]));
        for t in &self.tasks {
            if let How::Task(path) = &t.how {
                line(&["task", &t.entry, path, if t.on { "on" } else { "off" }, t.program.as_deref().unwrap_or("")]);
            }
        }
        self.links.iter().for_each(|(from, to)| line(&["link", from, to]));
        text += LAST;
        // Whole or not at all, so a power cut can't leave half of it.
        let half = file.with_extension("kept-new");
        std::fs::write(&half, text)?;
        std::fs::rename(half, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_kept_comes_back_and_half_of_it_never_does() {
        let task = Start { entry: "Backup".into(), how: How::Task("\\Mine\\Backup".into()), on: false, program: None };
        let slow = Slow {
            items: vec![Item { name: "Songs".into(), id: "Songs_abc!Songs".into(), program: None }, Item { name: "Paint Box".into(), id: "paint".into(), program: Some("c:\\paint\\pb.exe".into()) }],
            packages: [("songs_abc".to_string(), "c:\\songs".to_string())].into(),
            tasks: vec![task],
            links: [("c:\\menu\\paint.lnk".to_string(), "c:\\paint\\pb.exe".to_string())].into(),
        };
        let file = std::env::temp_dir().join(format!("desk-tools-kept-{}.txt", std::process::id()));
        assert_eq!(Slow::open(&file), None);
        slow.save(&file).unwrap();
        assert_eq!(Slow::open(&file), Some(slow));
        let text = std::fs::read_to_string(&file).unwrap();
        for bad in [&text[..text.len() / 2], &text[..text.len() - 3], "", &text.replace("paint\t", ""), &text.replace(", 1\n", ", 2\n")] {
            std::fs::write(&file, bad).unwrap();
            assert_eq!(Slow::open(&file), None, "{bad}");
        }
        std::fs::remove_file(file).unwrap();
    }
}
