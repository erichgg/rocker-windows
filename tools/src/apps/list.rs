//! Puts everything Windows knows about an app on one line. No reading here, only matching, so it can all be tested.
//!
//! A program belongs to the app whose own folder it's in. When two apps share a folder, it's the one the folder is named
//! after. If that's neither, neither gets it, because a date on the wrong app is worse than none.

use std::collections::{HashMap, HashSet};

use super::installed::{self, Entry};
use super::menu::{Item, family_in};
use super::starts::{How, Start};
use crate::disk::day::Day;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Opened {
    Now,
    /// From Windows' own note.
    Noted(Day),
    /// From Desk Control's.
    Seen(Day),
    Unknown,
}

impl Opened {
    pub fn day(self) -> Option<Day> {
        match self {
            Opened::Noted(d) | Opened::Seen(d) => Some(d),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Remove {
    /// Its own uninstaller, as the installer wrote it down.
    Command(String),
    /// Its page in Windows Settings, by its family.
    Store(String),
}

impl Remove {
    /// Whether it's sure to ask before it removes anything. Some go straight ahead and nothing says which, so only the
    /// kinds that are known to ask count, and the page asks for the rest.
    pub fn asks(&self) -> bool {
        let Remove::Command(command) = self else { return true };
        let (program, words) = super::split(&command.to_lowercase());
        let quiet = words.split_whitespace().any(|w| ["/s", "/silent", "/verysilent", "/quiet", "/q", "/qn", "/qb", "/passive", "-q", "-s", "--quiet", "--silent", "--force-uninstall"].contains(&w));
        let file = program.rsplit('\\').next().unwrap_or(&program);
        let inno = file.strip_prefix("unins").and_then(|n| n.strip_suffix(".exe")).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        let windows_installer = file == "msiexec.exe" || file == "msiexec";
        let bundle = program.contains("\\package cache\\");
        let browser = file == "setup.exe" && words.contains("--uninstall");
        !quiet && (inno || windows_installer || bundle || browser || program.contains("://"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub id: String,
    pub name: String,
    pub bytes: Option<u64>,
    /// Added up from its folder, not told by the app.
    pub counted: bool,
    pub opened: Opened,
    pub starts: Vec<Start>,
    /// In lower case. None when it isn't known, or isn't only its own.
    pub folder: Option<String>,
    /// The program that opens it, for making it start with Windows.
    pub program: Option<String>,
    pub icon: Icon,
    pub remove: Option<Remove>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Icon {
    Menu(String),
    File(String, i32),
    None,
}

impl App {
    pub fn starts_itself(&self) -> bool {
        self.starts.iter().any(|s| s.on)
    }

    pub fn from_store(&self) -> bool {
        matches!(self.remove, Some(Remove::Store(_)))
    }
}

/// What was read, before any of it is matched.
#[derive(Default)]
pub struct Found {
    pub entries: Vec<Entry>,
    pub items: Vec<Item>,
    /// Each Store family's folder. A part of Windows has none.
    pub packages: HashMap<String, String>,
    /// Lowercase paths of the programs with an open window.
    pub running: Vec<String>,
    /// What Windows noted. A shortcut is written as what it opens, when that's known.
    pub noted: Vec<(String, Day)>,
    pub seen: Vec<(String, Day)>,
    pub starts: Vec<Start>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub apps: Vec<App>,
    /// Things that start with Windows and belong to no app on the page.
    pub others: Vec<App>,
    /// How many supporting parts were left out.
    pub parts: usize,
    /// Desk Control has notes of its own.
    pub noting: bool,
}

const MICROSOFT: [&str; 2] = ["_8wekyb3d8bbwe", "_cw5n1h2txyewy"];
/// Windows doesn't work right without these, whatever its Settings page lets anyone do.
const WINDOWS: [&str; 5] = ["microsoft.sechealthui", "microsoft.desktopappinstaller", "microsoft.windowsstore", "microsoft.xboxgamingoverlay", "windows.immersivecontrolpanel"];

pub fn page(found: Found) -> Page {
    let noting = !found.seen.is_empty();
    let mut parts = 0;
    let mut apps: Vec<App> = vec![];
    // Which folder is whose. None is a part, or shared by two apps.
    let mut owners: HashMap<String, Option<usize>> = HashMap::new();
    let mut claims: HashMap<String, Vec<usize>> = HashMap::new();
    let mut entries = found.entries;
    // The same app twice, such as once for each kind of processor: the bigger one says more.
    entries.sort_by_key(|e| std::cmp::Reverse((e.bytes, e.name.len())));
    for e in entries {
        if installed::is_part(&e.name) {
            parts += 1;
            if let Some(f) = e.folder {
                owners.entry(f).or_insert(None);
            }
            continue;
        }
        let name = installed::plain(&e.name);
        let low = name.to_lowercase();
        let same = |a: &App| {
            let other = a.name.to_lowercase();
            other == low || (a.folder.is_some() && a.folder == e.folder && (other.contains(&low) || low.contains(&other)))
        };
        if apps.iter().any(same) {
            continue;
        }
        if let Some(f) = &e.folder {
            claims.entry(f.clone()).or_default().push(apps.len());
        }
        let icon = e.icon.map_or(Icon::None, |(file, n)| Icon::File(file, n));
        apps.push(App { id: e.id, name, bytes: e.bytes, counted: false, opened: Opened::Unknown, starts: vec![], folder: e.folder, program: None, icon, remove: e.uninstall.map(Remove::Command) });
    }
    // Those that said a folder is theirs when it's another's, such as a game that its shop removes.
    let mut mistaken: HashSet<usize> = HashSet::new();
    for (folder, all) in claims {
        let named: Vec<usize> = all.iter().copied().filter(|at| all.len() == 1 || installed::is_named(&folder, &apps[*at].name)).collect();
        let whose = if let [one] = named[..] { Some(one) } else { None };
        for at in all.into_iter().filter(|at| Some(*at) != whose) {
            apps[at].folder = None;
            mistaken.insert(at);
        }
        // A part's folder stays a part's.
        owners.entry(folder).or_insert(whose);
    }

    // The Start menu says where the program itself is. That fills in for an app that didn't say, or that only gave the
    // folder its installer is in.
    let by_name = |apps: &[App], name: &str| apps.iter().position(|a| a.name.eq_ignore_ascii_case(name) || a.name.eq_ignore_ascii_case(&installed::plain(name)));
    for item in &found.items {
        if let (Some(at), Some(program)) = (by_name(&apps, &item.name), &item.program)
            && owner(&owners, program) != Some(at)
            && let Some(folder) = program.rsplit_once('\\').and_then(|(folder, _)| installed::own_folder(folder))
            && !owners.contains_key(&folder)
        {
            owners.insert(folder.clone(), Some(at));
            apps[at].folder = Some(folder);
        }
    }

    // The Store's apps, one line for each, however many things it has in the Start menu.
    let noted_family: HashSet<String> = found.noted.iter().map(|(k, _)| k).chain(found.seen.iter().map(|(k, _)| k)).chain(&found.running).filter_map(|k| family_of(k)).collect();
    let mut families: HashMap<String, usize> = HashMap::new();
    let mut looked: HashSet<String> = HashSet::new();
    for item in &found.items {
        let Some(family) = item.family() else { continue };
        let key = family.to_lowercase();
        if !looked.insert(key.clone()) || WINDOWS.iter().any(|w| key.starts_with(w)) {
            continue;
        }
        let Some(folder) = found.packages.get(&key) else { continue };
        // Two apps can have one name. The one that's lost its folder can't be trusted to be this one.
        if let Some(at) = by_name(&apps, &item.name).filter(|at| !mistaken.contains(at)).or_else(|| owner(&owners, folder)) {
            families.insert(key, at);
            continue;
        }
        let windows_own = MICROSOFT.iter().any(|m| key.ends_with(m));
        if installed::is_part(&item.name) || windows_own && !noted_family.contains(&key) {
            parts += 1;
            continue;
        }
        owners.insert(folder.clone(), Some(apps.len()));
        families.insert(key, apps.len());
        apps.push(App {
            id: item.id.clone(),
            name: item.name.clone(),
            bytes: None,
            counted: false,
            opened: Opened::Unknown,
            starts: vec![],
            folder: Some(folder.clone()),
            program: None,
            icon: Icon::Menu(item.id.clone()),
            remove: Some(Remove::Store(family.to_string())),
        });
    }

    // Its line in the Start menu has the best picture, and says which program opens it.
    let mut ids: HashMap<String, usize> = HashMap::new();
    let mut best: HashMap<usize, (usize, usize)> = HashMap::new();
    for item in &found.items {
        let at = match item.family() {
            Some(family) => families.get(&family.to_lowercase()).copied(),
            None => by_name(&apps, &item.name).or_else(|| owner(&owners, item.program.as_deref()?)),
        };
        let Some(at) = at else { continue };
        ids.insert(item.id.to_lowercase(), at);
        let app = &mut apps[at];
        let rank = (likeness(&app.name, &item.name), item.name.len());
        if item.name.to_lowercase().contains("uninstall") || rank.0 == FAR || app.from_store() && rank.0 > 0 || best.get(&at).is_some_and(|b| *b <= rank) {
            continue;
        }
        best.insert(at, rank);
        app.icon = Icon::Menu(item.id.clone());
        app.program = item.program.clone().filter(|p| p.ends_with(".exe"));
    }

    let whose = |key: &str| -> Option<usize> {
        ids.get(key).copied().or_else(|| families.get(&family_of(key)?).copied()).or_else(|| owner(&owners, key)).or_else(|| {
            // A shortcut that's gone, or that opens something else first, still has the app's name. So does the folder a
            // game's shop put it in.
            let game = key.split_once("\\steamapps\\common\\").and_then(|(_, rest)| rest.split('\\').next());
            by_name(&apps, game.or_else(|| key.strip_suffix(".lnk")?.rsplit('\\').next())?)
        })
    };
    let noted: Vec<(usize, Opened)> = found.noted.iter().filter_map(|(k, d)| Some((whose(k)?, Opened::Noted(*d)))).collect();
    let seen: Vec<(usize, Opened)> = found.seen.iter().filter_map(|(k, d)| Some((whose(k)?, Opened::Seen(*d)))).collect();
    let running: Vec<usize> = found.running.iter().filter_map(|k| whose(k)).collect();
    let mut starts = vec![];
    for s in found.starts {
        let at = match &s.how {
            How::Store(family) => families.get(family).copied(),
            _ => s.program.as_deref().and_then(whose),
        };
        starts.push((at, s));
    }
    for (at, when) in noted.into_iter().chain(seen) {
        if when.day() > apps[at].opened.day() {
            apps[at].opened = when;
        }
    }
    for at in running {
        apps[at].opened = Opened::Now;
    }
    let mut others: Vec<App> = vec![];
    for (at, s) in starts {
        match at {
            Some(at) => apps[at].starts.push(s),
            None => others.extend(other(s, &found.running)),
        }
    }
    others.sort_by_key(|a| a.name.to_lowercase());
    Page { apps, others, parts, noting }
}

/// Something that starts with Windows, but isn't an app that was installed: a script, or a task.
fn other(s: Start, running: &[String]) -> Option<App> {
    let name = match (&s.how, s.entry.as_str()) {
        (_, "SecurityHealth") => "Windows Security icon".to_string(),
        // What the Store brings along that has no line in the Start menu is Windows' own.
        (How::Store(family), _) if MICROSOFT.iter().any(|m| family.ends_with(m)) => return None,
        (How::Store(family), _) => family.split('_').next().unwrap_or(family).rsplit('.').next().unwrap_or(family).to_string(),
        (How::Folder | How::FolderForEveryone, entry) => entry.rsplit_once('.').map_or(entry, |(n, _)| n).to_string(),
        (_, entry) => entry.to_string(),
    };
    let program = s.program.clone();
    // One that runs scripts may be running someone else's.
    let runs_scripts = |p: &str| ["python", "node", "cmd.", "powershell", "pwsh", "wscript", "java"].iter().any(|r| p.rsplit('\\').next().unwrap_or(p).starts_with(r));
    let opened = if program.as_ref().is_some_and(|p| !p.starts_with("c:\\windows\\") && !runs_scripts(p) && running.contains(p)) { Opened::Now } else { Opened::Unknown };
    let is_file = |p: &str| p.get(1..3) == Some(":\\");
    let folder = program.as_deref().filter(|p| is_file(p)).and_then(|p| p.rsplit_once('\\')).map(|(f, _)| f.to_string());
    let icon = program.clone().map_or(Icon::None, |p| if is_file(&p) { Icon::File(p, 0) } else { Icon::Menu(p) });
    Some(App { id: format!("start\\{:?}\\{}", s.how, s.entry), name, bytes: None, counted: false, opened, starts: vec![s], folder, program, icon, remove: None })
}

/// The least alike a line in the Start menu can be to an app.
const FAR: usize = 3;

/// How well a line's name fits the app: 0 is the same name, then fewer words of it, then more, such as "Chat Help".
fn likeness(app: &str, line: &str) -> usize {
    let words = |t: &str| installed::plain(t).to_lowercase().split_whitespace().map(String::from).collect::<HashSet<_>>();
    let (app, line) = (words(app), words(line));
    if app == line {
        0
    } else if line.is_subset(&app) {
        1
    } else if app.is_subset(&line) {
        2
    } else {
        FAR
    }
}

/// The app whose folder this is in. The deepest one, so a game inside a shop's folder is the game's.
fn owner(owners: &HashMap<String, Option<usize>>, path: &str) -> Option<usize> {
    let mut at = path;
    loop {
        if let Some(owner) = owners.get(at) {
            return *owner;
        }
        let (above, last) = at.rsplit_once('\\')?;
        // What's in here is the shop's games, never the shop.
        if last == "steamapps" {
            return None;
        }
        at = above;
    }
}

fn family_of(key: &str) -> Option<String> {
    family_in(key).or_else(|| key.split_once('!').map(|(f, _)| f.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, mb: u64, folder: &str) -> Entry {
        Entry { id: name.into(), name: name.into(), bytes: (mb > 0).then_some(mb << 20), folder: installed::own_folder(folder), icon: None, uninstall: Some(format!("{folder}\\unins000.exe")) }
    }
    fn item(name: &str, id: &str, program: &str) -> Item {
        Item { name: name.into(), id: id.into(), program: (!program.is_empty()).then(|| program.to_lowercase()) }
    }
    fn day(d: &str) -> Day {
        Day::read(d).unwrap()
    }
    fn get<'a>(p: &'a Page, name: &str) -> &'a App {
        p.apps.iter().find(|a| a.name == name).unwrap_or_else(|| panic!("{name} isn't there: {:?}", p.apps.iter().map(|a| &a.name).collect::<Vec<_>>()))
    }

    #[test]
    fn each_app_gets_its_own_date_and_no_other() {
        let shop = "C:\\Program Files (x86)\\Shop";
        let page = page(Found {
            entries: vec![
                entry("Shop", 500, shop),
                entry("Kart Game", 9000, &format!("{shop}\\common\\Kart")),
                entry("Kart Game Redistributable", 5, &format!("{shop}\\common\\Kart\\redist")),
                entry("Paint Box 3.1 (x64)", 80, "C:\\Program Files\\Paint Box"),
                entry("Mail", 90, "C:\\Suite"),
                entry("Diary", 70, "C:\\Suite"),
                entry("Lost", 0, "C:\\Program Files"),
                entry("Chat", 300, "C:\\Users\\Public\\AppData\\Local\\Chat"),
            ],
            items: vec![
                item("Shop", "Shop.Client", &format!("{shop}\\shop.exe")),
                item("Paint Box", "PaintBox.3", "C:\\Program Files\\Paint Box\\pb.exe"),
                item("Uninstall Paint Box", "x", "C:\\Program Files\\Paint Box\\unins000.exe"),
                item("Lost", "Lost.App", "C:\\Tools\\Lost\\lost.exe"),
                item("Songs", "Songs_abc!Songs", ""),
                item("Sums", "Microsoft.Sums_8wekyb3d8bbwe!App", ""),
                item("Prompt", "Microsoft.Prompt_8wekyb3d8bbwe!App", ""),
                item("Hidden part", "Inbox_cw5n1h2txyewy!App", ""),
            ],
            packages: [("songs_abc", "songs"), ("microsoft.sums_8wekyb3d8bbwe", "sums"), ("microsoft.prompt_8wekyb3d8bbwe", "prompt")].map(|(f, d)| (f.to_string(), format!("c:\\program files\\windowsapps\\{d}"))).into(),
            running: vec!["c:\\users\\public\\appdata\\local\\chat\\app-1.2\\chat.exe".into(), "c:\\suite\\mail.exe".into(), format!("{shop}\\common\\kart\\redist\\helper.exe").to_lowercase()],
            noted: vec![
                (format!("{shop}\\common\\kart\\kart.exe").to_lowercase(), day("2026-10-01")),
                ("paintbox.3".into(), day("2026-11-02")),
                ("c:\\menu\\paint box.lnk".into(), day("2026-11-05")),
                ("microsoft.prompt_8wekyb3d8bbwe!app".into(), day("2026-10-02")),
                ("c:\\program files\\windowsapps\\songs_1.2_x64__abc\\songs.exe".into(), day("2026-12-01")),
                ("lost.app".into(), day("2026-09-09")),
            ],
            seen: vec![("c:\\program files\\paint box\\pb.exe".into(), day("2026-12-20")), (format!("{shop}\\shop.exe").to_lowercase(), day("2026-12-24"))],
            starts: vec![],
        });
        assert_eq!(get(&page, "Kart Game").opened, Opened::Noted(day("2026-10-01")));
        assert_eq!(get(&page, "Shop").opened, Opened::Seen(day("2026-12-24")));
        assert_eq!(get(&page, "Paint Box").opened, Opened::Seen(day("2026-12-20")));
        assert_eq!(get(&page, "Paint Box").program.as_deref(), Some("c:\\program files\\paint box\\pb.exe"));
        assert_eq!(get(&page, "Songs").opened, Opened::Noted(day("2026-12-01")));
        assert_eq!(get(&page, "Lost").opened, Opened::Noted(day("2026-09-09")));
        assert_eq!(get(&page, "Chat").opened, Opened::Now);
        // Two in one folder: it can't be told which was running, so neither is said to be.
        assert_eq!((get(&page, "Mail").opened, get(&page, "Diary").opened), (Opened::Unknown, Opened::Unknown));
        // Windows apps count once they have been opened.
        assert_eq!(get(&page, "Prompt").opened, Opened::Noted(day("2026-10-02")));
        assert!(!page.apps.iter().any(|a| ["Sums", "Hidden part"].contains(&a.name.as_str())));
        assert_eq!(page.parts, 2);
    }

    #[test]
    fn one_app_with_two_entries_is_one_line() {
        let page = page(Found { entries: vec![entry("EA Ball 27", 900, "C:\\EA\\Ball"), entry("Ball 27", 0, "C:\\EA\\Ball"), entry("Zip 7.1 (x64)", 5, ""), entry("Zip 7.1 (x86)", 4, "")], ..Default::default() });
        assert_eq!(page.apps.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["EA Ball 27", "Zip"]);
        assert!(page.apps[0].folder.is_some());
    }

    #[test]
    fn a_folder_two_apps_claim_is_the_one_its_named_after() {
        let page = page(Found {
            entries: vec![
                entry("Shop", 500, "C:\\Games Shop\\Shop"),
                // Its uninstaller is the shop's, so it seems to be in the shop's folder.
                entry("Town Game", 900, "C:\\Games Shop\\Shop"),
                entry("Cloud", 300, "C:\\Local\\Cloud\\26.1.2"),
                entry("Pictures", 5, "C:\\Local\\Cloud"),
                entry("Card Tools", 40, "C:\\Maker\\Setup Files\\Card.{1}"),
                entry("Studio Community 2026", 9000, "C:\\Studio"),
            ],
            items: vec![
                item("Pictures", "Maker.Pictures_abc!App", ""),
                item("Card Tools", "card.tools", "C:\\Maker\\Card Tools\\cards.exe"),
                item("Blend for Studio 2026", "blend", "C:\\Studio\\blend.exe"),
                item("Studio 2026", "studio", "C:\\Studio\\studio.exe"),
                item("Studio Installer Help", "help", "C:\\Studio\\help.exe"),
            ],
            packages: [("maker.pictures_abc".to_string(), "c:\\program files\\windowsapps\\pictures".to_string())].into(),
            noted: vec![
                ("c:\\games shop\\shop\\shop.exe".into(), day("2026-12-01")),
                ("c:\\games shop\\shop\\steamapps\\common\\town game\\town.exe".into(), day("2026-12-03")),
                ("c:\\games shop\\shop\\steamapps\\common\\gone\\gone.exe".into(), day("2026-12-09")),
                ("c:\\local\\cloud\\cloud.exe".into(), day("2026-12-04")),
                ("maker.pictures_abc!app".into(), day("2026-11-01")),
            ],
            starts: vec![Start { entry: "Pictures.lnk".into(), how: How::Folder, on: true, program: Some("maker.pictures_abc!app".into()) }],
            ..Default::default()
        });
        assert_eq!(get(&page, "Shop").opened, Opened::Noted(day("2026-12-01")));
        assert_eq!(get(&page, "Town Game").opened, Opened::Noted(day("2026-12-03")));
        assert_eq!(get(&page, "Cloud").opened, Opened::Noted(day("2026-12-04")));
        assert_eq!(get(&page, "Card Tools").folder.as_deref(), Some("c:\\maker\\card tools"));
        assert_eq!(get(&page, "Studio Community 2026").program.as_deref(), Some("c:\\studio\\studio.exe"));
        // Two with one name: only the Store's was opened, and only it starts with Windows.
        let pictures: Vec<&App> = page.apps.iter().filter(|a| a.name == "Pictures").collect();
        assert_eq!(pictures.iter().map(|a| (a.from_store(), a.opened, a.starts_itself())).collect::<Vec<_>>(), [(false, Opened::Unknown, false), (true, Opened::Noted(day("2026-11-01")), true)]);
        assert!(page.others.is_empty());
    }

    #[test]
    fn what_starts_goes_with_its_app_or_on_a_line_of_its_own() {
        let start = |entry: &str, how: How, program: &str| Start { entry: entry.into(), how, on: true, program: Some(program.into()) };
        let page = page(Found {
            entries: vec![entry("Chat", 300, "C:\\Chat")],
            starts: vec![start("ChatUpdate", How::App("Run"), "c:\\chat\\update.exe"), start("Backup at sign-in", How::Task("\\Backup at sign-in".into()), "c:\\tools\\backup.exe"), start("Watch", How::Task("\\Watch".into()), "c:\\scripts\\pythonw.exe")],
            running: vec!["c:\\scripts\\pythonw.exe".into(), "c:\\tools\\backup.exe".into()],
            ..Default::default()
        });
        assert!(get(&page, "Chat").starts_itself());
        assert_eq!((page.others[0].name.as_str(), page.others[0].opened, page.others[0].remove.is_none()), ("Backup at sign-in", Opened::Now, true));
        // What runs its script is running, but maybe for something else.
        assert_eq!((page.others[1].name.as_str(), page.others[1].opened), ("Watch", Opened::Unknown));
    }

    #[test]
    fn only_an_uninstaller_known_to_ask_is_left_to_it() {
        for (command, asks) in [
            ("\"C:\\A\\unins000.exe\"", true),
            ("\"C:\\A\\unins000.exe\" /SILENT", false),
            ("MsiExec.exe /X{1}", true),
            ("MsiExec.exe /X{1} /qn", false),
            ("shop://uninstall/12", true),
            ("\"C:\\ProgramData\\Package Cache\\{1}\\kit.exe\" /uninstall", true),
            ("\"C:\\B\\Installer\\setup.exe\" --uninstall --system-level", true),
            ("C:\\A\\Update.exe --uninstall", false),
            ("\"C:\\A\\uninstall.exe\" /S", false),
            // Some of these ask and some don't, and nothing tells them apart.
            ("\"C:\\A\\Uninstall A.exe\" /currentuser", false),
        ] {
            assert_eq!(Remove::Command(command.into()).asks(), asks, "{command}");
        }
    }
}
