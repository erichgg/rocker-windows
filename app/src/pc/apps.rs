//! Sorts processes into the apps a person would name.
//!
//! A process belongs to the nearest app at or above it in the line of what started what. Helpers (shells, runtimes, and
//! web views) are never an app of their own, so they go to whatever started them. The names below are for programs whose
//! own file doesn't give a plain one; everything else is called what its file says.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::jobs::Label;
use super::read::{self, About, RawProcess};
use super::{Key, SHARED};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    App,
    /// It runs agents, so ending it stops their work.
    Agents,
    /// Desk Control itself.
    Own,
    /// Commands whose starter has gone.
    Left,
    /// Part of Windows. Never ended from here.
    Windows,
    /// What no process accounts for.
    Shared,
}

impl Kind {
    pub fn can_end(self) -> bool {
        matches!(self, Kind::App | Kind::Agents | Kind::Left)
    }
}

pub const WINDOWS: &str = "Windows";
pub const LEFT: &str = "Left by closed programs";
const OWN: &str = "Rocker";
/// The shared app label for T3 Code processes.
pub const T3: &str = "T3 Code";
pub const LINUX: &str = "Linux (WSL)";
/// The process Windows counts WSL's memory under.
pub const LINUX_MEMORY: &str = "vmmemwsl";
const HOSTS: [&str; 5] = [T3, "Claude", "Codex", "Visual Studio Code", "Cursor"];

/// Part of a program's path or file name, in lower case, and what to call the app. The first match wins.
const NAMES: &[(&str, &str)] = &[
    ("\\steam\\", "Steam"),
    ("steamservice", "Steam"),
    ("\\powertoys\\", "PowerToys"),
    ("\\microsoft.commandpalette_", "PowerToys"),
    ("\\proton\\drive", "Proton Drive"),
    ("\\protonvpn", "Proton VPN"),
    ("\\proton\\vpn", "Proton VPN"),
    ("\\epic games\\launcher", "Epic Games"),
    ("\\epic games\\ue_", "Unreal Engine"),
    ("\\unrealengine\\", "Unreal Engine"),
    ("\\t3code\\", T3),
    ("\\.t3\\", T3),
    ("\\ollama\\", "Ollama"),
    ("\\acrobat", "Adobe Acrobat"),
    ("\\adobe\\arm\\", "Adobe Acrobat"),
    ("\\adobegcclient\\", "Adobe Acrobat"),
    ("\\driver and support assistant\\", "Intel Driver Assistant"),
    ("\\xboxservice\\", "Xbox"),
    ("\\microsoft gameinput\\", "Xbox"),
    ("\\microsoft.gamingapp_", "Xbox"),
    ("\\microsoft.gamingservices_", "Xbox"),
    ("\\apple\\mobile device support\\", "Apple Devices"),
    ("\\microsoft\\onedrive\\", "OneDrive"),
    ("\\microsoft onedrive\\", "OneDrive"),
    ("\\microsoft.yourphone_", "Phone Link"),
    ("\\spotifyab.spotifymusic_", "Spotify"),
    ("\\claude_", "Claude"),
    ("\\openai.codex_", "Codex"),
    ("\\microsoft vs code\\", "Visual Studio Code"),
    ("\\microsoft.windowsterminal_", "Terminal"),
    ("\\wsl\\", LINUX),
    ("\\desk control\\", OWN),
    ("\\rocker\\", OWN),
    ("\\asus\\", "ASUS"),
];

/// Programs outside the Windows folder that are still part of Windows.
const PART_OF_WINDOWS: [&str; 6] = [
    "\\windows defender\\",
    "\\windowsapps\\microsoftwindows.",
    "\\windowsapps\\microsoft.widgetsplatformruntime_",
    "\\windowsapps\\microsoft.startexperiencesapp_",
    "\\windowsapps\\microsoft.sechealthui_",
    "\\common files\\microsoft shared\\ink\\",
];

/// Named by who made them, because their own files give a driver's name.
const MAKERS: [(&str, &str); 6] =
    [("nvidia", "NVIDIA"), ("realtek", "Realtek Audio"), ("intel", "Intel drivers"), ("asus", "ASUS"), ("logitech", "Logitech"), ("advanced micro", "AMD")];

/// Helpers that belong to whatever started them, by file name.
const HELPERS: &[&str] = &[
    "bash", "cargo", "chrome-headless-shell", "cl", "cloudflared", "cmd", "conhost", "crashpad_handler", "deno", "bun", "ffmpeg", "gh", "git",
    "git-remote-https", "java", "link", "msedgewebview2", "node", "npm", "openconsole", "perl", "pip", "powershell", "pwsh", "py", "python", "python3",
    "pythonw", "rg", "ruby", "rustc", "ssh", "uv", "uvx", "vctip", "wscript", "cscript",
];
const HELPER_FOLDERS: [&str; 5] = ["\\git\\", "\\ms-playwright\\", "\\appdata\\local\\temp\\", "\\vc\\tools\\msvc\\", "\\node_modules\\"];

/// Plain names for the parts he'll meet most.
const PARTS: &[(&str, &str)] = &[
    ("msmpeng", "Defender, the virus scanner"),
    ("memory compression", "Compressed memory"),
    ("svchost", "Windows services"),
    (LINUX_MEMORY, "Linux and what runs in it"),
    ("dwm", "Draws the windows on screen"),
    ("secure system", "Protected sign-in secrets"),
    ("explorer", "Desktop, taskbar, and folders"),
    ("wmiprvse", "Answers questions about the PC"),
    ("startmenuexperiencehost", "Start menu"),
    ("searchindexer", "Search index"),
    ("searchhost", "Search"),
    ("searchfilterhost", "Search index"),
    ("searchprotocolhost", "Search index"),
    ("runtimebroker", "Permissions of Store apps"),
    ("textinputhost", "Typing and emoji panels"),
    ("lockapp", "Lock screen"),
    ("spoolsv", "Printing"),
    ("nissrv", "Defender, the network check"),
    ("registry", "Windows' settings, the registry"),
    ("system", "The System process"),
    ("lsass", "Sign-in"),
    ("taskmgr", "Windows' Task Manager"),
    ("steamwebhelper", "Steam pages"),
    ("steamservice", "Steam updater"),
    ("bash", "Shells"),
    ("sh", "Shells"),
    ("cmd", "Command windows"),
    ("conhost", "Command windows"),
    ("openconsole", "Command windows"),
    ("powershell", "PowerShell scripts"),
    ("pwsh", "PowerShell scripts"),
    ("sleep", "Timers"),
    ("timeout", "Timers"),
    ("python", "Python scripts"),
    ("pythonw", "Python scripts"),
    ("node", "Node scripts"),
    ("gh", "GitHub tools"),
    ("git", "Git"),
    ("msedgewebview2", "Web pages inside it"),
];

/// What one process of a browser, or of an app built on one, is there for. A part whose name isn't here is named by its file.
pub const TABS: &str = "Tabs and extensions";
const PAGES: &str = "Pages it shows";
const DRAWING: &str = "Drawing the pages";
const MEDIA: &str = "Video and sound";
const SOUND: &str = "Sound";
const INTERNET: &str = "Internet connection";
const WORKERS: &str = "Helpers";
const ROLES: [&str; 7] = [TABS, PAGES, DRAWING, MEDIA, SOUND, INTERNET, WORKERS];

/// These have tabs. In any other app built the same way, they're the pages it shows its own window with.
const BROWSERS: [&str; 8] = ["firefox", "chrome", "msedge", "brave", "vivaldi", "opera", "chromium", "librewolf"];

/// Whether this app is split into parts that all end with its main one.
pub fn ends_with_its_main(parts: &[super::Part]) -> bool {
    parts.iter().any(|p| ROLES.contains(&p.name.as_str()))
}

/// What the app's own program is called when nothing says more.
pub fn itself(app: &str) -> String {
    format!("{app} itself")
}

/// What one program is, by its file alone.
#[derive(Debug, Clone, PartialEq)]
enum Who {
    Windows,
    App(Rc<str>),
    Helper,
    Agent(&'static str),
}

/// What's known about a program's file. Read once for each file.
#[derive(Debug)]
struct Program {
    path: Option<Rc<str>>,
    /// The file name in lower case, without `.exe`.
    stem: String,
    description: String,
    who: Who,
    /// For an app's own program: what tells it from a stranger with the same name.
    origin: Option<Origin>,
}

/// Where a program comes from. A name isn't enough, because two makers can both call something Launcher.
#[derive(Debug, Clone, PartialEq, Default)]
struct Origin {
    /// Named by the list in this file, so every program with this name is that app.
    listed: bool,
    /// Who made it, the way it's written.
    company: String,
    /// The company, when the name is what that company calls the whole product. Two of those are one app wherever they are.
    maker: Option<String>,
    /// The folder it's installed in, without the parts of the path that change with each version. The program's own path when
    /// it's loose among others, such as in Downloads.
    home: String,
}

/// What a tool that packs programs writes when nobody filled the company in. It says nothing about who made it.
const NOBODY: [&str; 5] = ["defaultcompany", "github, inc.", "my company", "company name", "todo: <company name>"];
/// Folders inside an app's own.
const INSIDE: [&str; 23] = [
    "bin", "binaries", "x64", "x86", "64bit", "32bit", "win64", "win32", "win-x64", "amd64", "arm64", "current", "application", "resources", "lib", "libexec",
    "release", "app", "service", "services", "helper", "helpers", "updater",
];
/// Folders where programs that have nothing to do with each other lie side by side.
const LOOSE: [&str; 20] = [
    "program files", "program files (x86)", "common files", "programdata", "local", "roaming", "locallow", "programs", "downloads", "desktop", "documents",
    "temp", "tmp", "windows", "system32", "syswow64", "tools", "apps", "games", "portable",
];

/// `1.2.3`, `v1.2`, or `app-1.0.9174`, which is where an app that updates itself keeps each version.
fn is_version(folder: &str) -> bool {
    let number = ["app-", "version-", "v"].iter().find_map(|p| folder.strip_prefix(p)).unwrap_or(folder);
    let number = number.split(['-', '_', '+']).next().unwrap_or_default();
    number.starts_with(|c: char| c.is_ascii_digit()) && number.contains('.') && number.chars().all(|c| c.is_ascii_digit() || c == '.')
}

fn home(path: &str) -> &str {
    let split = |f: &'_ str| f.rfind('\\').map(|at| (at, f[at + 1..].to_lowercase()));
    // A Store app's folder has its version in its name.
    let store = path.to_ascii_lowercase().find("\\windowsapps\\").map(|at| at + 13);
    if let Some(end) = store.and_then(|from| Some(from + path[from..].find('_')?)) {
        return &path[..end];
    }
    let mut folder = &path[..path.rfind('\\').unwrap_or(0)];
    while let Some((at, _)) = split(folder).filter(|(_, last)| INSIDE.contains(&last.as_str()) || is_version(last)) {
        folder = &folder[..at];
    }
    let Some((at, last)) = split(folder) else { return path };
    let loose = LOOSE.contains(&last.as_str()) || split(&folder[..at]).is_some_and(|(_, up)| up == "users");
    if loose { path } else { folder }
}

impl Origin {
    fn new(listed: bool, path: &str, about: &About) -> Origin {
        let company = clean(&about.company);
        let known = !company.is_empty() && !NOBODY.contains(&company.to_lowercase().as_str());
        Origin {
            listed,
            maker: (known && !about.product.is_empty()).then(|| company.to_lowercase()),
            company: if known { company } else { String::new() },
            home: home(path).into(),
        }
    }

    /// Both say who made them, and it isn't the same.
    fn stranger(&self, other: &Origin) -> bool {
        !self.listed && !self.company.is_empty() && !other.company.is_empty() && !self.company.eq_ignore_ascii_case(&other.company)
    }
}

/// One app: every program that has been seen to be part of it.
#[derive(Debug)]
struct Group {
    /// What it's chosen by. It stays the same for as long as this runs, whatever else opens.
    id: String,
    name: String,
    listed: bool,
    company: String,
    makers: Vec<String>,
    homes: Vec<String>,
}

impl Group {
    /// Decision (28 Dec 2026): two makers with one product name in one folder count as one app. It's very rare, and splitting
    /// one of his real apps in two would be worse.
    fn is(&self, name: &str, o: &Origin) -> bool {
        let home = |h: &String| h.eq_ignore_ascii_case(&o.home);
        self.name == name && (self.listed && o.listed || o.maker.as_ref().is_some_and(|m| self.makers.contains(m)) || self.homes.iter().any(home))
    }

    /// Nothing about this one is new.
    fn knows(&self, o: &Origin) -> bool {
        (self.listed || !o.listed) && o.maker.as_ref().is_none_or(|m| self.makers.contains(m)) && self.homes.iter().any(|h| h.eq_ignore_ascii_case(&o.home))
    }
}

#[derive(Debug, Default)]
struct Groups {
    list: Vec<Group>,
    made: usize,
}

impl Groups {
    /// These are one app, along with everything that was already known to be the same as any of them.
    fn join(&mut self, name: &str, these: &[&Origin]) {
        let mine: Vec<usize> = (0..self.list.len()).filter(|&i| these.iter().any(|o| self.list[i].is(name, o))).collect();
        if let [only] = mine[..] && these.iter().all(|o| self.list[only].knows(o)) {
            return;
        }
        let at = mine.first().copied().unwrap_or_else(|| {
            self.made += 1;
            // One that this file named goes by its name alone, like the rows that aren't one program.
            let id = if these.iter().any(|o| o.listed) { name.into() } else { format!("{name}\n{}", self.made) };
            self.list.push(Group { id, name: name.into(), listed: false, company: String::new(), makers: Vec::new(), homes: Vec::new() });
            self.list.len() - 1
        });
        for i in mine.into_iter().skip(1).rev() {
            let g = self.list.remove(i);
            let into = &mut self.list[at];
            into.listed |= g.listed;
            if into.company.is_empty() {
                into.company = g.company;
            }
            into.makers.extend(g.makers);
            into.homes.extend(g.homes);
        }
        let into = &mut self.list[at];
        for o in these {
            into.listed |= o.listed;
            if into.company.is_empty() {
                into.company = o.company.clone();
            }
            into.makers.extend(o.maker.clone().filter(|m| !into.makers.contains(m)));
            into.homes.extend((!into.homes.iter().any(|h| h.eq_ignore_ascii_case(&o.home))).then(|| o.home.clone()));
        }
    }

    fn learn(&mut self, nodes: &[Node]) {
        let app = |n: &'_ Node| if let (Who::App(name), Some(o)) = (&n.program.who, &n.program.origin) { Some((name.clone(), o.clone())) } else { None };
        let mut done = HashSet::new();
        for n in nodes.iter().filter(|n| done.insert(Rc::as_ptr(&n.program))) {
            if let Some((name, o)) = app(n) {
                self.join(&name, &[&o]);
            }
        }
        // A program that this one started, with the same name, is part of it too, unless they say different people made them.
        for at in 0..nodes.len() {
            let Some((name, o)) = app(&nodes[at]).filter(|(name, _)| self.list.iter().filter(|g| g.name == **name).count() > 1) else { continue };
            let above = line(nodes, at)[1..].iter().find_map(|&i| app(&nodes[i]).filter(|(n, _)| *n == name));
            if let Some((_, up)) = above.filter(|(_, up)| !o.stranger(up)) {
                self.join(&name, &[&up, &o]);
            }
        }
    }

    fn of(&self, program: &Program) -> Option<&Group> {
        let (Who::App(name), Some(o)) = (&program.who, &program.origin) else { return None };
        self.list.iter().find(|g| g.is(name, o))
    }

    /// What to call each app that's open, so no two are called the same. `alone` are the rows that aren't one program.
    fn names(&self, open: &HashSet<&str>, alone: &HashSet<String>) -> HashMap<String, String> {
        let open: Vec<&Group> = self.list.iter().filter(|g| open.contains(g.id.as_str())).collect();
        let place = |g: &Group| g.homes.first().map_or(String::new(), |h| h.trim_end_matches('\\').rsplit('\\').next().unwrap_or_default().to_string());
        let name = |g: &&Group| {
            let twins: Vec<&&Group> = open.iter().filter(|o| o.name == g.name && o.id != g.id).collect();
            let name = match () {
                _ if g.listed || twins.is_empty() && !alone.contains(g.name.as_str()) => g.name.clone(),
                _ if !g.company.is_empty() && !twins.iter().any(|o| o.company.eq_ignore_ascii_case(&g.company)) => format!("{} by {}", g.name, g.company),
                _ if !place(g).is_empty() && !twins.iter().any(|o| place(o).eq_ignore_ascii_case(&place(g))) => {
                    // Loose among others, so its home is the program itself.
                    if place(g).to_lowercase().ends_with(".exe") { format!("{} ({})", g.name, place(g)) } else { format!("{} in {}", g.name, place(g)) }
                }
                _ => format!("{} in {}", g.name, g.homes.first().map_or("", |h| h)),
            };
            (g.id.clone(), name)
        };
        open.iter().map(name).collect()
    }
}

/// How well a program's file fits the app's name, for choosing the one whose picture and folder stand for the app.
pub fn fits(program: &str, app: &str) -> u8 {
    let letters = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let file = program.rsplit('\\').next().unwrap_or_default();
    let (file, app) = (letters(file.strip_suffix(".exe").unwrap_or(file)), letters(app));
    match () {
        _ if file == app => 2,
        _ if !file.is_empty() && (app.starts_with(&file) || file.starts_with(&app)) => 1,
        _ => 0,
    }
}

impl Program {
    fn from_git(&self) -> bool {
        self.path.as_deref().is_some_and(|p| p.to_lowercase().contains("\\git\\"))
    }
}

pub struct Sorted {
    /// What it's called. No two apps that are open have the same name.
    pub app: String,
    /// Which app it is, whatever it's called just now.
    pub id: String,
    pub kind: Kind,
    pub part: String,
    /// Whose chat it's for and in which project, when that's known.
    pub note: String,
    /// The first process of the chat or the job this belongs to, so two with one name stay apart.
    pub chat: Option<Key>,
    /// The job this part is.
    pub job: Option<String>,
    /// The job that started this, and the first process of it, even when it's in an app of its own.
    pub started_by: Option<(String, Key)>,
    pub program: Option<String>,
    /// This is the app's own program and not a helper.
    pub main: bool,
    /// An agent's own program, such as Claude's.
    pub agent: bool,
    /// What to call this one process. Empty when nothing says.
    pub called: String,
    pub above: Option<Key>,
    /// The place in the list of the process that made it this app.
    pub(super) by: Option<usize>,
}

#[cfg(test)]
impl Sorted {
    pub fn made(id: &str, app: &str) -> Sorted {
        Sorted {
            app: app.into(),
            id: id.into(),
            kind: Kind::App,
            part: itself(app),
            note: String::new(),
            chat: None,
            job: None,
            started_by: None,
            program: None,
            main: false,
            agent: false,
            called: String::new(),
            above: None,
            by: None,
        }
    }
}

#[derive(Default)]
pub struct Names {
    programs: HashMap<String, Rc<Program>>,
    groups: Groups,
    /// What each running process is, and what its settings or folder said when it was asked, once.
    seen: HashMap<Key, Seen>,
    drives: Vec<(String, String)>,
    shells: Shells,
    /// The services in each process, and when Windows was asked.
    services: (HashMap<u32, Vec<String>>, Option<Instant>),
    /// What another tool says the chats and their jobs are called.
    pub labels: Vec<Label>,
    /// Never start another program to find something out.
    pub alone: bool,
}

/// What Git Bash knows and Windows doesn't. It starts a program through a copy of itself that ends at once, so to Windows
/// the program has no starter, and a running agent's commands would look like something left behind. Its own `ps` still knows.
#[derive(Default)]
struct Shells {
    /// Who really started each one, or None when nobody did.
    starter: HashMap<Key, Option<Key>>,
    /// The answer that's on its way, and which ones it's about.
    asked: Option<(read::Answer, Vec<Key>)>,
    last: Option<Instant>,
}

/// Asking takes a small program about 50 ms, so it's not asked about every short command.
const ASK_EVERY: Duration = Duration::from_secs(5);

impl Shells {
    fn learn(&mut self, listing: &str, about: &[Key], processes: &[RawProcess]) {
        // Its number, its starter's, its group's, and then Windows' own number for it. A letter in front marks a stopped one.
        let number = |t: Option<&str>| t.and_then(|t| t.parse::<u32>().ok());
        let rows: Vec<(u32, u32, u32)> = listing
            .lines()
            .filter_map(|l| {
                let mut words = l.trim_start_matches(['S', 'I', 'O', ' ']).split_whitespace();
                Some((number(words.next())?, number(words.next())?, number(words.nth(1))?))
            })
            .collect();
        let above = |id: u32| rows.iter().find(|r| r.2 == id).map(|r| r.1);
        for key in about {
            // A copy that waits for its program isn't listed, but the program is.
            let up = above(key.id).or_else(|| processes.iter().filter(|p| p.parent == key.id).find_map(|p| above(p.key.id)));
            let up = up.and_then(|up| rows.iter().find(|r| r.0 == up)).and_then(|r| processes.iter().find(|p| p.key.id == r.2));
            self.starter.insert(*key, up.map(|p| p.key).filter(|k| k != key && k.born <= key.born));
        }
    }

    /// `ps` from beside the shell that's running, so nothing has to be found or set up.
    fn ask(&mut self, nodes: &[Node], lost: Vec<Key>) {
        let folder = nodes.iter().find_map(|n| n.program.path.as_deref()?.to_lowercase().split_once("\\usr\\bin\\").map(|(f, _)| f.to_string()));
        self.last = Some(Instant::now());
        self.asked = folder.and_then(|f| read::answer(&format!("{f}\\usr\\bin\\ps.exe"), &["-l"])).map(|r| (r, lost));
    }
}

struct Seen {
    program: Rc<Program>,
    /// Which app's agents started it, for a command whose starter has gone.
    marked: Option<Option<&'static str>>,
    folder: Option<String>,
    /// What it's there for, in an app that runs its own program many times.
    role: Option<Option<&'static str>>,
    /// The service it runs, for one of the many copies of the program that runs them.
    service: Option<String>,
}

/// One process in the line of what started what.
struct Node {
    key: Key,
    /// Its place in the list, if it's still running and really is the one that started this.
    parent: Option<usize>,
    program: Rc<Program>,
    /// Its place in the labels.
    label: Option<usize>,
}

impl Names {
    /// `patience` is how long to wait for what only a helper knows. The page never waits, and is right a second later.
    pub fn sort(&mut self, processes: &[RawProcess], patience: Duration) -> Vec<Sorted> {
        let place: HashMap<u32, usize> = processes.iter().enumerate().map(|(i, p)| (p.key.id, i)).collect();
        let mut nodes: Vec<Node> = processes
            .iter()
            .map(|p| {
                // Windows uses the numbers again, so a "parent" that started later is a stranger.
                let parent = place.get(&p.parent).copied().filter(|&i| processes[i].key.born <= p.key.born && processes[i].key != p.key);
                Node { key: p.key, parent, program: self.program(p), label: self.labels.iter().position(|l| l.is(p.key)) }
            })
            .collect();
        self.join_shells(processes, &mut nodes, &place, patience);
        let mut sorted: Vec<Sorted> = (0..nodes.len()).map(|i| self.one(&nodes, i)).collect();
        self.tell_apart(&nodes, &mut sorted);
        let here: HashSet<Key> = processes.iter().map(|p| p.key).collect();
        self.seen.retain(|k, _| here.contains(k));
        self.shells.starter.retain(|k, _| here.contains(k));
        sorted
    }

    /// Two apps with one name are two rows, and each says which it is.
    fn tell_apart(&mut self, nodes: &[Node], sorted: &mut [Sorted]) {
        self.groups.learn(nodes);
        let of: Vec<Option<&Group>> = sorted.iter().map(|s| self.groups.of(&nodes[s.by?].program).filter(|g| g.name == s.app)).collect();
        let alone: HashSet<String> = sorted.iter().zip(&of).filter(|(_, g)| g.is_none()).map(|(s, _)| s.app.clone()).collect();
        let names = self.groups.names(&of.iter().flatten().map(|g| g.id.as_str()).collect(), &alone);
        for (s, g) in sorted.iter_mut().zip(&of) {
            let Some(g) = g else { continue };
            s.id = g.id.clone();
            let name = &names[&g.id];
            if s.part == itself(&s.app) {
                s.part = itself(name);
            }
            s.app = name.clone();
        }
    }

    fn join_shells(&mut self, processes: &[RawProcess], nodes: &mut [Node], place: &HashMap<u32, usize>, patience: Duration) {
        let lost = |shells: &Shells, nodes: &[Node]| -> Vec<Key> {
            nodes.iter().filter(|n| n.parent.is_none() && n.program.who == Who::Helper && !shells.starter.contains_key(&n.key)).map(|n| n.key).collect()
        };
        let unknown = lost(&self.shells, nodes);
        if !self.alone && self.shells.asked.is_none() && !unknown.is_empty() && self.shells.last.is_none_or(|t| t.elapsed() >= ASK_EVERY) {
            self.shells.ask(nodes, unknown);
        }
        if let Some((answer, about)) = self.shells.asked.take() {
            match answer.output.recv_timeout(patience) {
                Ok(listing) => self.shells.learn(&listing, &about, processes),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => self.shells.asked = Some((answer, about)),
                Err(_) => {}
            }
        }
        for n in nodes.iter_mut().filter(|n| n.parent.is_none()) {
            let up = self.shells.starter.get(&n.key).copied().flatten();
            n.parent = up.and_then(|k| place.get(&k.id).copied().filter(|&i| processes[i].key == k));
        }
    }

    fn program(&mut self, p: &RawProcess) -> Rc<Program> {
        if let Some(seen) = self.seen.get(&p.key) {
            return seen.program.clone();
        }
        if self.drives.is_empty() {
            self.drives = read::drives();
        }
        let path = read::program(p.key.id, &self.drives);
        // A new version of an app is a new path, so what's known about a path stays true while this runs.
        let program = self.programs.entry(path.clone().unwrap_or_else(|| p.name.clone())).or_insert_with(|| {
            let about = path.as_deref().map(read::about).unwrap_or_default();
            Rc::new(describe(path.as_deref(), &p.name, about, &windows_folder()))
        });
        let program = program.clone();
        self.seen.insert(p.key, Seen { program: program.clone(), marked: None, folder: None, role: None, service: None });
        program
    }

    fn one(&mut self, nodes: &[Node], at: usize) -> Sorted {
        let me = &nodes[at];
        let line = line(nodes, at);
        let owner = owner(nodes, &line).unwrap_or_else(|| match self.marked(me.key) {
            // Shells hand a command over and end, which breaks the line, but the command still says who asked for it.
            Some(app) => Owner { app: app.into(), kind: Kind::Agents, by: None },
            // Not looked up yet. While agents are running it's far more likely to be one of theirs, and never safe to call left over.
            None if !self.shells.starter.contains_key(&me.key) && me.program.from_git() && nodes.iter().any(|n| n.program.who == Who::App(T3.into())) => {
                Owner { app: T3.into(), kind: Kind::Agents, by: None }
            }
            None => Owner { app: LEFT.into(), kind: Kind::Left, by: None },
        });
        let program = &me.program;
        let called = self.called(me);
        let (mut part, mut chat) = match owner.kind {
            Kind::Agents => self.agent_part(nodes, &line, &owner),
            Kind::App => (self.role(nodes, at, &owner).map_or_else(|| part(program, &owner), String::from), None),
            _ => (part(program, &owner), None),
        };
        // `DSAService` says nothing to him, and Windows' own list of services has a name for it.
        if owner.kind == Kind::App && coded(&part) && part == program.description && !called.is_empty() {
            part = called.split(": ").next().unwrap_or_default().into();
        }
        let (mut note, mut job, mut started_by) = (String::new(), None, None);
        let labelled = line.iter().enumerate().find_map(|(up, &i)| Some((up, nodes[i].key, &self.labels[nodes[i].label?])));
        if let Some((up, key, label)) = labelled {
            started_by = label.job.clone().map(|j| (j, key));
            // An app that a job opened keeps its own name. One that is the job, such as a game engine at work, takes the job's.
            let inside = owner.by.and_then(|by| line.iter().position(|i| *i == by)).is_none_or(|by| up <= by);
            if owner.kind == Kind::Agents || label.job.is_some() && inside && matches!(owner.kind, Kind::App | Kind::Left) {
                (part, note, chat, job) = (label.name.clone(), label.note.clone(), Some(key), label.job.clone());
            }
        }
        let main = owner.by == Some(at) && owner.kind != Kind::Windows;
        Sorted {
            program: owner.by.and_then(|i| nodes[i].program.path.as_deref().map(String::from)),
            id: owner.app.clone(),
            app: owner.app,
            by: owner.by,
            kind: owner.kind,
            part,
            note,
            chat,
            job,
            started_by,
            main,
            agent: matches!(program.who, Who::Agent(_)),
            above: me.parent.map(|i| nodes[i].key),
            called,
        }
    }

    fn called(&mut self, me: &Node) -> String {
        let shared = me.program.stem == "svchost";
        if !shared && !coded(&me.program.description) {
            return me.program.description.clone();
        }
        let known = |names: &Self| names.seen.get(&me.key).and_then(|s| s.service.clone());
        if known(self).is_none() && self.services.1.is_none_or(|t| t.elapsed() >= ASK_EVERY) {
            self.services = (read::services(), Some(Instant::now()));
        }
        if known(self).is_none() && let Some(seen) = self.seen.get_mut(&me.key) {
            let short = |name: &str| clean(name.split(": ").next().unwrap_or_default());
            seen.service = self.services.0.get(&me.key.id).map(|all| match &all[..] {
                [one] => clean(one),
                [one, other] => format!("{} and {}", short(one), short(other)),
                [one, rest @ ..] => format!("{} and {} others", short(one), rest.len()),
                [] => String::new(),
            });
            // Most programs aren't a service, and one that isn't won't become one.
            if !shared && seen.service.is_none() {
                seen.service = Some(me.program.description.clone());
            }
        }
        known(self).unwrap_or_else(|| me.program.description.clone())
    }

    fn agent_part(&mut self, nodes: &[Node], line: &[usize], owner: &Owner) -> (String, Option<Key>) {
        let me = &nodes[line[0]].program;
        let agents = || line.iter().filter_map(|&i| if let Who::Agent(a) = nodes[i].program.who { Some((i, a)) } else { None });
        match agents().next() {
            Some((_, "Codex")) => {
                let runs = line.iter().take_while(|&&i| nodes[i].program.stem != "codex").any(|&i| nodes[i].program.stem.contains("command-runner"));
                let what = match () {
                    _ if runs => "Commands Codex is running",
                    _ if matches!(me.who, Who::Agent(_)) => "Codex's chats",
                    _ => "Helpers Codex started",
                };
                (what.into(), None)
            }
            Some((_, agent)) => {
                // Agents start agents of their own, so the chat is the topmost one.
                let top = agents().filter(|(_, a)| *a == agent).last().map_or(line[0], |(i, _)| i);
                let key = nodes[top].key;
                let folder = self.folder(key);
                (if folder.is_empty() { "Claude chat".into() } else { format!("Claude chat in {folder}") }, Some(key))
            }
            None if owner.by == Some(line[0]) || matches!(me.who, Who::App(_)) => (itself(&owner.app), None),
            None if owner.by.is_none() => ("Commands its chats are running".into(), None),
            None => (format!("Tools {} started", owner.app), None),
        }
    }

    /// Only for an app's own program while it's running more than once. One alone is the app, so nothing has to be asked.
    fn role(&mut self, nodes: &[Node], at: usize, owner: &Owner) -> Option<&'static str> {
        let me = &nodes[at];
        let own = matches!(me.program.who, Who::App(_)) && part(&me.program, owner) == itself(&owner.app);
        if !own || !nodes.iter().enumerate().any(|(i, n)| i != at && Rc::ptr_eq(&n.program, &me.program)) {
            return None;
        }
        let browser = BROWSERS.contains(&me.program.stem.as_str());
        let seen = self.seen.get_mut(&me.key)?;
        *seen.role.get_or_insert_with(|| inside::role(me.key.id, browser))
    }

    fn marked(&mut self, key: Key) -> Option<&'static str> {
        let seen = self.seen.get_mut(&key)?;
        *seen.marked.get_or_insert_with(|| inside::started_by(key.id))
    }

    fn folder(&mut self, key: Key) -> String {
        let Some(seen) = self.seen.get_mut(&key) else { return String::new() };
        seen.folder.get_or_insert_with(|| inside::folder(key.id).unwrap_or_default()).clone()
    }
}

/// Whose a program is, going by its file alone.
pub enum Belongs {
    App(String),
    Windows,
    /// A shell or a runtime, so the file doesn't say.
    Helper,
}

pub fn belongs(path: Option<&str>, name: &str) -> Belongs {
    let about = path.map(read::about).unwrap_or_default();
    match describe(path, name, about, &windows_folder()).who {
        Who::App(name) => Belongs::App(name.to_string()),
        Who::Agent(name) => Belongs::App(name.into()),
        Who::Windows => Belongs::Windows,
        Who::Helper => Belongs::Helper,
    }
}

/// The folder a script or a command works in, which says more about it than the program that runs it. None for an app.
pub fn works_in(id: u32, path: &str) -> Option<String> {
    let name = path.rsplit('\\').next()?;
    matches!(belongs(Some(path), name), Belongs::Helper).then(|| inside::folder(id)).flatten().filter(|f| !f.is_empty() && !f.eq_ignore_ascii_case("system32"))
}

/// The process, what started it, what started that, and so on.
fn line(nodes: &[Node], at: usize) -> Vec<usize> {
    let mut line = vec![at];
    while let Some(up) = nodes[line[line.len() - 1]].parent
        && !line.contains(&up)
    {
        line.push(up);
    }
    line
}

struct Owner {
    app: String,
    kind: Kind,
    /// The process that made it this app.
    by: Option<usize>,
}

/// The nearest app at or above. None for a helper whose starter has gone.
fn owner(nodes: &[Node], line: &[usize]) -> Option<Owner> {
    let app = |name: &str, by| {
        let kind = match name {
            OWN => Kind::Own,
            T3 => Kind::Agents,
            _ => Kind::App,
        };
        Some(Owner { app: name.into(), kind, by: Some(by) })
    };
    for (n, &i) in line.iter().enumerate() {
        match &nodes[i].program.who {
            Who::App(name) => return app(name, i),
            Who::Agent(agent) => {
                // An agent is part of the app that hosts it. One started from a terminal is its own app.
                let host = line[n..].iter().find_map(|&j| match &nodes[j].program.who {
                    Who::App(name) if HOSTS.contains(&&**name) => Some((name.clone(), j)),
                    _ => None,
                });
                let (name, by) = host.unwrap_or_else(|| (format!("{agent} in a terminal").into(), i));
                return Some(Owner { app: name.to_string(), kind: Kind::Agents, by: Some(by) });
            }
            // A script that Windows started, such as a scheduled task, isn't part of Windows.
            Who::Windows if n > 0 && nodes[line[n - 1]].program.stem != "conhost" && nodes[line[n - 1]].program.stem != "msedgewebview2" => {
                let top = &nodes[line[n - 1]].program;
                let name = plain(&top.stem).map(String::from).unwrap_or_else(|| title(&top.stem));
                return Some(Owner { app: name, kind: Kind::App, by: Some(line[n - 1]) });
            }
            Who::Windows => return Some(Owner { app: WINDOWS.into(), kind: Kind::Windows, by: Some(i) }),
            Who::Helper => {}
        }
    }
    None
}

fn part(program: &Program, owner: &Owner) -> String {
    match (plain(&program.stem), &program.who) {
        (Some(name), _) => name.into(),
        (None, Who::Windows) => "Other Windows parts".into(),
        _ if program.path.is_none() && program.stem.starts_with("vmmem") => "What runs in it".into(),
        (None, Who::Helper) if program.from_git() => "Small commands".into(),
        (None, Who::App(_)) if program.description.is_empty() || program.description.contains(&owner.app) => itself(&owner.app),
        (None, _) if program.description.is_empty() => title(&program.stem),
        (None, _) => program.description.clone(),
    }
}

/// One word with capitals inside it, such as `GamingServices`, is what a programmer called it.
fn coded(text: &str) -> bool {
    !text.contains(' ') && text.chars().filter(|c| c.is_uppercase()).count() > 1 && text.chars().any(|c| c.is_lowercase())
}

/// Whether a part's name is one from this file, and not what a program calls itself.
pub fn named_here(name: &str) -> bool {
    PARTS.iter().any(|(_, plain)| *plain == name)
}

fn plain(stem: &str) -> Option<&'static str> {
    PARTS.iter().find(|(s, _)| *s == stem).map(|(_, name)| *name)
}

/// `some-tool` as "Some-tool".
fn title(stem: &str) -> String {
    let mut letters = stem.chars();
    letters.next().map(|c| c.to_uppercase().chain(letters).collect()).unwrap_or_else(|| "Unnamed".into())
}

fn windows_folder() -> String {
    let folder = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into()).to_lowercase();
    format!("{}\\", folder.trim_end_matches('\\'))
}

fn describe(path: Option<&str>, name: &str, about: About, windows: &str) -> Program {
    let low = path.unwrap_or(name).to_lowercase().replace("\\bin\\..\\", "\\");
    let file = low.rsplit('\\').next().unwrap_or(&low);
    let stem = file.strip_suffix(".exe").unwrap_or(file).to_string();
    let company = about.company.to_lowercase();
    if !low.contains('\\') && let Some(name) = machine(name) {
        return Program { path: path.map(Into::into), stem, description: String::new(), who: Who::App(name.into()), origin: None };
    }
    let known = identify(path.is_some().then_some(low.as_str()), &stem, &company, windows);
    let listed = known.is_some();
    let who = known.unwrap_or_else(|| named(&stem, &about));
    let origin = matches!(who, Who::App(_)).then(|| Origin::new(listed, path.unwrap_or_default(), &about));
    Program { path: path.map(Into::into), stem, description: clean(&about.description), who, origin }
}

/// Windows counts a virtual machine's memory under a process that has no file, and puts whose it is after `vmmem`.
fn machine(name: &str) -> Option<String> {
    let whose = name.get(..5).filter(|n| n.eq_ignore_ascii_case("vmmem")).map(|_| name[5..].trim_matches([' ', '-', '_']))?;
    Some(match whose.to_lowercase().as_str() {
        "" => "A virtual machine".into(),
        "wsl" => LINUX.into(),
        "windowssandbox" => "Windows Sandbox".into(),
        _ => format!("{whose} (virtual machine)"),
    })
}

/// None when nothing in this file names it, and then it's called what its own file says.
fn identify(path: Option<&str>, stem: &str, company: &str, windows: &str) -> Option<Who> {
    let maker = || MAKERS.iter().find(|(m, _)| company.starts_with(m)).map(|(_, name)| Who::App((*name).into()));
    // The few with no file are Windows' own, apart from the memory a virtual PC holds.
    let Some(path) = path.filter(|p| p.contains('\\')) else {
        return Some(Who::Windows);
    };
    // Claude's own desktop app has the same file name as the agent, and so does Codex's.
    if !path.contains("\\windowsapps\\") {
        if stem == "claude" && !path.contains("anthropicclaude") {
            return Some(Who::Agent("Claude"));
        }
        if stem.starts_with("codex") || stem == "node_repl" {
            return Some(Who::Agent("Codex"));
        }
    }
    if HELPERS.contains(&stem) {
        return Some(Who::Helper);
    }
    if PART_OF_WINDOWS.iter().any(|p| path.contains(p)) {
        return Some(Who::Windows);
    }
    if path.starts_with(windows) || path.starts_with("\\systemroot\\") {
        // Drivers put their programs in the Windows folder too.
        return if company.is_empty() || company.contains("microsoft") { Some(Who::Windows) } else { maker() };
    }
    if !path.contains("\\steamapps\\") {
        if let Some((_, name)) = NAMES.iter().find(|(part, _)| path.contains(part)) {
            return Some(if path.contains("\\.t3\\") && !path.contains("t3-") { Who::Helper } else { Who::App((*name).into()) });
        }
        if HELPER_FOLDERS.iter().any(|f| path.contains(f)) {
            return Some(Who::Helper);
        }
    }
    if path.contains("\\nvidia corporation\\") {
        return Some(Who::App("NVIDIA".into()));
    }
    None
}

fn named(stem: &str, about: &About) -> Who {
    let product = clean(&about.product);
    let name = match () {
        _ if !product.is_empty() && !product.starts_with("Microsoft Windows") => product,
        _ if !about.description.is_empty() => clean(&about.description),
        _ => title(stem),
    };
    let name = name.strip_suffix(".exe").map(String::from).unwrap_or(name);
    Who::App(if name == SHARED || name == WINDOWS || name == LEFT { format!("{name} ({stem})").into() } else { name.into() })
}

fn clean(text: &str) -> String {
    let text = text.replace(['®', '™', '©'], "").replace("(R)", "").replace("(TM)", "").replace(" (Beta)", "").replace(" (x64)", "");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What a browser's process says it's for, going by the words it was started with. None unless one of them is certain.
///
/// Chromium, and every app built on it, gives each process but the main one a `--type`. Firefox marks its own with
/// `-contentproc` and puts the kind last. An address can be in there too, so words inside quotes don't count as either.
fn role_of(line: &[u16], browser: bool) -> Option<&'static str> {
    let is = |word: &[u16], text: &str| word.iter().copied().eq(text.encode_utf16());
    let after = |word: &[u16], start: &str| word.len() >= start.len() && is(&word[..start.len()], start);
    let words = || {
        let mut quoted = false;
        line.split(move |c| {
            quoted ^= *c == u16::from(b'"');
            *c == u16::from(b' ') && !quoted
        })
        .filter(|w| !w.is_empty())
    };
    let pages = if browser { TABS } else { PAGES };
    if words().any(|w| is(w, "-contentproc")) {
        let last = words().last()?;
        return Some(match () {
            _ if is(last, "tab") => pages,
            _ if is(last, "gpu") => DRAWING,
            _ if is(last, "rdd") => MEDIA,
            _ if is(last, "socket") => INTERNET,
            _ => WORKERS,
        });
    }
    let kind = &words().find(|w| after(w, "--type="))?["--type=".len()..];
    let service = |name: &str| words().any(|w| after(w, "--utility-sub-type=") && is(&w["--utility-sub-type=".len()..], name));
    match () {
        _ if is(kind, "renderer") => Some(pages),
        _ if is(kind, "gpu-process") => Some(DRAWING),
        _ if is(kind, "utility") && service("audio.mojom.AudioService") => Some(SOUND),
        _ if is(kind, "utility") && service("network.mojom.NetworkService") => Some(INTERNET),
        _ if is(kind, "utility") || is(kind, "crashpad-handler") => Some(WORKERS),
        _ => None,
    }
}

/// Three small looks inside one of his own processes: the last part of the folder it works in, whether an agent's app
/// started it, and which part of a browser it is. Nothing else that's read is kept, written down, or shown.
pub(super) mod inside {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Environment::GetCommandLineW;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ};

    struct Inside {
        process: HANDLE,
        /// Where Windows keeps what the process was started with.
        start: usize,
    }

    impl Drop for Inside {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.process) };
        }
    }

    impl Inside {
        fn open(id: u32) -> Option<Inside> {
            unsafe {
                let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, id);
                if process.is_null() {
                    return None;
                }
                let mut inside = Inside { process, start: 0 };
                let mut basic = [0usize; 6]; // PROCESS_BASIC_INFORMATION. The second is where the process keeps its own details
                let size = size_of_val(&basic) as u32;
                if NtQueryInformationProcess(process, ProcessBasicInformation, (&raw mut basic).cast(), size, null_mut()) != 0 {
                    return None;
                }
                inside.start = inside.number(basic[1] + 0x20)?;
                Some(inside)
            }
        }

        fn bytes(&self, at: usize, length: usize) -> Option<Vec<u8>> {
            let mut out = vec![0u8; length];
            let good = unsafe { ReadProcessMemory(self.process, at as *const c_void, out.as_mut_ptr().cast(), length, null_mut()) } != 0;
            good.then_some(out)
        }

        fn number(&self, at: usize) -> Option<usize> {
            Some(usize::from_le_bytes(self.bytes(at, 8)?.try_into().ok()?)).filter(|n| *n != 0)
        }
    }

    pub fn folder(id: u32) -> Option<String> {
        let inside = Inside::open(id)?;
        let length = u16::from_le_bytes(inside.bytes(inside.start + 0x38, 2)?.try_into().ok()?) as usize;
        let text = inside.bytes(inside.number(inside.start + 0x40)?, length)?;
        let text: Vec<u16> = text.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let text = String::from_utf16_lossy(&text);
        Some(text.trim_end_matches('\\').rsplit('\\').next()?.to_string())
    }

    pub fn started_by(id: u32) -> Option<&'static str> {
        let inside = Inside::open(id)?;
        let (at, length) = (inside.number(inside.start + 0x80)?, inside.number(inside.start + 0x3F0)?.min(256 << 10));
        let mut settings = inside.bytes(at, length)?;
        let has = |name: &str| {
            let name: Vec<u8> = ['\0'].into_iter().chain(name.chars()).flat_map(|c| (c as u16).to_le_bytes()).collect();
            settings.windows(name.len()).step_by(2).any(|w| w == name)
        };
        let found = if has("T3CODE_") {
            Some(super::T3)
        } else if has("CLAUDECODE=") {
            Some("Claude in a terminal")
        } else {
            None
        };
        wipe(&mut settings); // there can be passwords in there
        found
    }

    /// The words a process was started with. They can hold an address or a file's name, so whoever asks wipes them at once.
    /// Only for a process he started himself.
    fn line(id: u32) -> Option<Vec<u16>> {
        let inside = Inside::open(id).filter(|i| his(i.process))?;
        let length = u16::from_le_bytes(inside.bytes(inside.start + 0x70, 2)?.try_into().ok()?) as usize;
        let mut bytes = inside.bytes(inside.number(inside.start + 0x78)?, length)?;
        let line = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        wipe(&mut bytes);
        Some(line)
    }

    pub fn role(id: u32, browser: bool) -> Option<&'static str> {
        let mut line = line(id)?;
        let role = super::role_of(&line, browser);
        wipe(&mut line);
        role
    }

    /// Whether this program's own words are where the others' are looked for, held up against the documented way of asking.
    pub fn finds_its_own_words() -> Option<bool> {
        let mut found = line(std::process::id())?;
        let known = unsafe { GetCommandLineW() };
        let same = (0..found.len()).all(|i| unsafe { *known.add(i) } == found[i] && found[i] != 0) && unsafe { *known.add(found.len()) } == 0;
        let any = !found.is_empty();
        wipe(&mut found);
        Some(any && same)
    }

    /// Looking at it afterwards stops the compiler from leaving the wiping out.
    fn wipe<T: Default + Copy>(memory: &mut [T]) {
        memory.fill(T::default());
        std::hint::black_box(memory);
    }

    /// Whether a process runs as the person this one runs as.
    fn his(process: HANDLE) -> bool {
        // The answer points into the memory it was written to, so that stays where it is until both are compared.
        let user = |process: HANDLE, out: &mut [usize; 32]| unsafe {
            let (mut token, mut got) = (null_mut(), 0u32);
            if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let good = GetTokenInformation(token, TokenUser, out.as_mut_ptr().cast(), size_of_val(out) as u32, &mut got) != 0;
            CloseHandle(token);
            good
        };
        let (mut me, mut them) = ([0usize; 32], [0usize; 32]);
        user(unsafe { GetCurrentProcess() }, &mut me)
            && user(process, &mut them)
            && unsafe { EqualSid((*me.as_ptr().cast::<TOKEN_USER>()).User.Sid, (*them.as_ptr().cast::<TOKEN_USER>()).User.Sid) != 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(line: &str, browser: bool) -> Option<&'static str> {
        role_of(&line.encode_utf16().collect::<Vec<_>>(), browser)
    }

    #[test]
    fn a_browser_says_what_each_process_is_for() {
        let chromium = |words: &str| role(&format!("\"C:\\Program Files\\Made Up\\made up.exe\" {words} --lang=en-US"), true);
        assert_eq!(chromium("--type=renderer --extension-process"), Some(TABS));
        assert_eq!(chromium("--type=gpu-process"), Some(DRAWING));
        assert_eq!(chromium("--type=utility --utility-sub-type=audio.mojom.AudioService"), Some(SOUND));
        assert_eq!(chromium("--type=utility --utility-sub-type=network.mojom.NetworkService"), Some(INTERNET));
        assert_eq!(chromium("--type=utility --utility-sub-type=storage.mojom.StorageService"), Some(WORKERS));
        assert_eq!(chromium("--type=crashpad-handler"), Some(WORKERS));
        let gecko = |words: &str| role(&format!("\"C:\\Program Files\\Made Up\\made up.exe\" -contentproc -childID 3 {words}"), true);
        assert_eq!(gecko("{0b1c} 3 tab"), Some(TABS));
        assert_eq!(gecko("{0b1c} 3 gpu "), Some(DRAWING));
        assert_eq!(gecko("{0b1c} 3 rdd"), Some(MEDIA));
        assert_eq!(gecko("{0b1c} 3 socket"), Some(INTERNET));
        assert_eq!(gecko("{0b1c} 3 utility"), Some(WORKERS));
    }

    #[test]
    fn an_app_without_tabs_shows_pages() {
        assert_eq!(role("app.exe --type=renderer", false), Some(PAGES));
        assert_eq!(role("app.exe -contentproc 3 tab", false), Some(PAGES));
    }

    #[test]
    fn what_is_not_certain_keeps_its_old_name() {
        let unsure = ["", "--profile-directory=Default", "--type=", "--type=something-new", "--kind=renderer --types=renderer", "tab"];
        for line in unsure.map(|words| format!("app.exe {words}")) {
            assert_eq!(role(&line, true), None, "{line}");
        }
        // An address he opened can say anything.
        assert_eq!(role("app.exe \"https://example.com/?a= --type=renderer\"", true), None);
        assert_eq!(role("app.exe \"-contentproc x tab\" tab", true), None);
    }

    /// Programs as they'd be on a PC: the path, the product, the company, and which one started it.
    fn sorted(names: &mut Names, list: &[(&str, &str, &str, Option<usize>)]) -> Vec<(String, String)> {
        let key = |i: usize| Key { id: u32::MAX - 4 - i as u32 * 4, born: 10 + i as i64 };
        let raw: Vec<RawProcess> = list
            .iter()
            .enumerate()
            .map(|(i, (path, product, company, above))| {
                let name = path.rsplit('\\').next().unwrap().to_string();
                let about = About { product: product.to_string(), description: String::new(), company: company.to_string() };
                let program = names.programs.entry(path.to_string()).or_insert_with(|| Rc::new(describe(Some(path), &name, about, "c:\\windows\\"))).clone();
                names.seen.insert(key(i), Seen { program, marked: None, folder: None, role: Some(None), service: Some(String::new()) });
                RawProcess { key: key(i), parent: above.map_or(0, |a| key(a).id), name, cpu: 0, memory: 1 << 20, io: 0, threads: 1, handles: 1, session: 1 }
            })
            .collect();
        names.alone = true;
        names.sort(&raw, Duration::ZERO).into_iter().map(|s| (s.id, s.app)).collect()
    }

    #[test]
    fn strangers_with_one_name_are_two_apps() {
        let mut names = Names::default();
        let one = ("C:\\Program Files\\Contoso\\Launcher.exe", "Launcher", "Contoso", None);
        let two = ("C:\\Program Files\\Fabrikam\\Launcher.exe", "Launcher", "Fabrikam", None);
        let alone = sorted(&mut names, &[one]);
        assert_eq!(alone[0].1, "Launcher");
        let both = sorted(&mut names, &[one, two]);
        assert_eq!((both[0].1.as_str(), both[1].1.as_str()), ("Launcher by Contoso", "Launcher by Fabrikam"));
        assert_ne!(both[0].0, both[1].0);
        // The one that was chosen is still the one that's chosen.
        assert_eq!(alone[0].0, both[0].0);
        // One starting the other doesn't make them one, when each says who made it.
        let both = sorted(&mut names, &[one, (two.0, two.1, two.2, Some(0))]);
        assert_ne!(both[0].0, both[1].0);
        // When nothing says who made them, the folder tells them apart, and then the whole path.
        let nobody = |path: &'static str| (path, "Tray", "", None);
        let list = sorted(&mut Names::default(), &[nobody("C:\\One\\tray.exe"), nobody("C:\\Two\\tray.exe"), nobody("D:\\Two\\bin\\tray.exe")]);
        assert_eq!(list.iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["Tray in One", "Tray in C:\\Two", "Tray in D:\\Two"]);
        // Loose in one folder isn't installed together.
        let list = sorted(&mut Names::default(), &[nobody("C:\\Users\\Public\\Downloads\\tray.exe"), nobody("C:\\Users\\Public\\Downloads\\tray (1).exe")]);
        assert_ne!(list[0].0, list[1].0);
        assert_eq!((list[0].1.as_str(), list[1].1.as_str()), ("Tray (tray.exe)", "Tray (tray (1).exe)"));
        // One that only calls itself what this file calls another keeps out of it.
        let list = sorted(&mut Names::default(), &[("D:\\Steam\\steam.exe", "Steam", "Valve Corporation", None), ("C:\\Odd\\s.exe", "Steam", "Somebody", None)]);
        assert_eq!((list[0].1.as_str(), list[1].1.as_str()), ("Steam", "Steam by Somebody"));
    }

    #[test]
    fn an_app_of_many_programs_is_one_app() {
        let same = |list: &[(&str, &str, &str, Option<usize>)]| {
            let list = sorted(&mut Names::default(), list);
            assert!(list.iter().all(|l| *l == list[0]), "{list:?}");
            assert!(!list[0].1.contains(" by ") && !list[0].1.contains(" in "), "{list:?}");
        };
        // Helpers in version folders, beside an updater, and with nobody's name in any of them.
        same(&[
            ("C:\\Users\\Public\\AppData\\Local\\Chat\\Update.exe", "Chat", "", None),
            ("C:\\Users\\Public\\AppData\\Local\\Chat\\app-1.0.9174\\Chat.exe", "Chat", "", None),
            ("C:\\Users\\Public\\AppData\\Local\\Chat\\app-1.0.9175\\resources\\helper.exe", "Chat", "", None),
        ]);
        // Installed in two places by one maker.
        same(&[
            ("C:\\Program Files\\Web\\Application\\web.exe", "Web", "Contoso Ltd.", None),
            ("C:\\Program Files (x86)\\Contoso\\Web Updater\\2.1\\up.exe", "Web", "Contoso Ltd.", None),
        ]);
        // A helper somewhere else that says nothing about who made it, but the app started it.
        same(&[("C:\\Program Files\\Draw\\draw.exe", "Draw", "Contoso", None), ("C:\\ProgramData\\DrawCache\\h.exe", "Draw", "", Some(0))]);
        // Two versions of one Store app.
        same(&[
            ("C:\\Program Files\\WindowsApps\\Maker.Notes_1.2.0.0_x64__abc123\\Notes.exe", "Notes", "", None),
            ("C:\\Program Files\\WindowsApps\\Maker.Notes_1.3.0.0_x64__abc123\\svc\\n.exe", "Notes", "", None),
        ]);
    }

    #[test]
    fn a_programs_home_leaves_out_what_changes() {
        for (path, is) in [
            ("C:\\Program Files\\Web\\Application\\130.0.6723.92\\crash.exe", "C:\\Program Files\\Web"),
            ("C:\\Program Files\\Web\\web.exe", "C:\\Program Files\\Web"),
            ("C:\\Program Files\\WindowsApps\\Maker.Notes_1.2.0.0_x64__abc\\n.exe", "C:\\Program Files\\WindowsApps\\Maker.Notes"),
            ("C:\\Program Files\\Recorder\\bin\\64bit\\recorder64.exe", "C:\\Program Files\\Recorder"),
            ("C:\\Tools\\a.exe", "C:\\Tools\\a.exe"),
            ("D:\\a.exe", "D:\\a.exe"),
            ("C:\\Users\\Public\\a.exe", "C:\\Users\\Public\\a.exe"),
        ] {
            assert_eq!(home(path), is);
        }
        assert!(is_version("app-1.0.9174") && is_version("v2.1") && is_version("130.0.6723.92") && !is_version("2048") && !is_version("7-zip"));
        assert_eq!((fits("C:\\Steam\\steam.exe", "Steam"), fits("C:\\x\\steamservice.exe", "Steam"), fits("C:\\x\\up.exe", "Steam")), (2, 1, 0));
    }

    #[test]
    fn only_what_windows_calls_wsl_is_linux() {
        let app = |name: &str| match describe(None, name, About::default(), "c:\\windows\\").who {
            Who::App(app) => app.to_string(),
            who => format!("{who:?}"),
        };
        assert_eq!(app("vmmemWSL"), LINUX);
        assert_eq!(app("vmmem"), "A virtual machine");
        assert_eq!(app("vmmemWindowsSandbox"), "Windows Sandbox");
        assert_eq!(app("vmmemTest-Server"), "Test-Server (virtual machine)");
        assert_eq!(app("Memory Compression"), "Windows");
    }

    #[test]
    fn a_programmers_name_is_told_from_a_plain_one() {
        assert!(["DSAService", "GamingServices", "GameInput", "LockApp.exe"].iter().all(|t| coded(t)));
        assert!(["Settings", "NVIDIA", "", "Runtime Broker", "Print Spooler"].iter().all(|t| !coded(t)));
    }

    #[test]
    fn its_own_words_are_found_and_never_named() {
        assert_eq!(inside::finds_its_own_words(), Some(true));
        assert_eq!(inside::role(std::process::id(), true), None);
        assert_eq!(inside::role(4, true), None, "Windows' own process isn't his");
    }
}
