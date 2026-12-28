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
    ("\\wsl\\", "Linux (WSL)"),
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
    ("dwm", "Draws the windows on screen"),
    ("secure system", "Protected sign-in secrets"),
    ("explorer", "Desktop, taskbar, and folders"),
    ("wmiprvse", "Answers questions about the PC"),
    ("startmenuexperiencehost", "Start menu"),
    ("searchindexer", "Search index"),
    ("searchhost", "Search"),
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
}

impl Program {
    fn from_git(&self) -> bool {
        self.path.as_deref().is_some_and(|p| p.to_lowercase().contains("\\git\\"))
    }
}

pub struct Sorted {
    pub app: String,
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
    pub above: Option<Key>,
}

#[derive(Default)]
pub struct Names {
    programs: HashMap<String, Rc<Program>>,
    /// What each running process is, and what its settings or folder said when it was asked, once.
    seen: HashMap<Key, Seen>,
    drives: Vec<(String, String)>,
    shells: Shells,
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
        let sorted = (0..nodes.len()).map(|i| self.one(&nodes, i)).collect();
        let here: HashSet<Key> = processes.iter().map(|p| p.key).collect();
        self.seen.retain(|k, _| here.contains(k));
        self.shells.starter.retain(|k, _| here.contains(k));
        sorted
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
        self.seen.insert(p.key, Seen { program: program.clone(), marked: None, folder: None });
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
        let (mut part, mut chat) = match owner.kind {
            Kind::Agents => self.agent_part(nodes, &line, &owner),
            _ => (part(program, &owner), None),
        };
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
            app: owner.app,
            kind: owner.kind,
            part,
            note,
            chat,
            job,
            started_by,
            main,
            agent: matches!(program.who, Who::Agent(_)),
            above: me.parent.map(|i| nodes[i].key),
        }
    }

    fn agent_part(&mut self, nodes: &[Node], line: &[usize], owner: &Owner) -> (String, Option<Key>) {
        let me = &nodes[line[0]].program;
        let agents = || line.iter().filter_map(|&i| if let Who::Agent(a) = nodes[i].program.who { Some((i, a)) } else { None });
        match agents().next() {
            Some((_, "Codex")) => {
                let runs = line.iter().take_while(|&&i| nodes[i].program.stem != "codex").any(|&i| nodes[i].program.stem.contains("command-runner"));
                let what = match () {
                    _ if runs => "Commands Codex is running",
                    _ if matches!(me.who, Who::Agent(_)) => "Codex, all its chats",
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
            None if owner.by == Some(line[0]) || matches!(me.who, Who::App(_)) => (format!("{} itself", owner.app), None),
            None if owner.by.is_none() => ("Commands its chats are running".into(), None),
            None => (format!("Tools {} started", owner.app), None),
        }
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
        (None, Who::Helper) if program.from_git() => "Small commands".into(),
        (None, Who::App(_)) if program.description.is_empty() || program.description.contains(&owner.app) => format!("{} itself", owner.app),
        (None, _) if program.description.is_empty() => title(&program.stem),
        (None, _) => program.description.clone(),
    }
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
    let who = identify(path.is_some().then_some(low.as_str()), &stem, &about, &company, windows);
    Program { path: path.map(Into::into), stem, description: clean(&about.description), who }
}

fn identify(path: Option<&str>, stem: &str, about: &About, company: &str, windows: &str) -> Who {
    let maker = || MAKERS.iter().find(|(m, _)| company.starts_with(m)).map(|(_, name)| Who::App((*name).into()));
    // The few with no file are Windows' own, apart from the memory a virtual PC holds.
    let Some(path) = path.filter(|p| p.contains('\\')) else {
        return if stem.starts_with("vmmem") { Who::App("Virtual PCs".into()) } else { Who::Windows };
    };
    // Claude's own desktop app has the same file name as the agent, and so does Codex's.
    if !path.contains("\\windowsapps\\") {
        if stem == "claude" && !path.contains("anthropicclaude") {
            return Who::Agent("Claude");
        }
        if stem.starts_with("codex") || stem == "node_repl" {
            return Who::Agent("Codex");
        }
    }
    if HELPERS.contains(&stem) {
        return Who::Helper;
    }
    if PART_OF_WINDOWS.iter().any(|p| path.contains(p)) {
        return Who::Windows;
    }
    if path.starts_with(windows) || path.starts_with("\\systemroot\\") {
        // Drivers put their programs in the Windows folder too.
        return if company.is_empty() || company.contains("microsoft") { Who::Windows } else { maker().unwrap_or_else(|| named(stem, about)) };
    }
    if !path.contains("\\steamapps\\") {
        if let Some((_, name)) = NAMES.iter().find(|(part, _)| path.contains(part)) {
            return if path.contains("\\.t3\\") && !path.contains("t3-") { Who::Helper } else { Who::App((*name).into()) };
        }
        if HELPER_FOLDERS.iter().any(|f| path.contains(f)) {
            return Who::Helper;
        }
    }
    if path.contains("\\nvidia corporation\\") {
        return Who::App("NVIDIA".into());
    }
    named(stem, about)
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

/// Two small looks inside one of his own processes: the last part of the folder it works in, and whether an agent's app
/// started it. Nothing else that's read is kept.
pub(super) mod inside {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ};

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
        settings.fill(0); // there can be passwords in there
        found
    }
}
