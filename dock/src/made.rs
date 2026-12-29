//! A made-up dock, for measuring, tests, and pictures: apps that don't exist, with the icons of small programs that
//! come with Windows. Nothing here looks at his real windows, pins, mic, or sound.

use std::sync::Arc;

use crate::draw::Picture;
use crate::icons::Icons;
use crate::look::{Look, Mark};
use crate::model::{App, Face, Mic, Net, Status, TextSize, View, Win};

/// Names for them, and the Windows program whose icon each borrows.
const PROGRAMS: [(&str, &str); 30] = [
    ("Notes", "notepad.exe"),
    ("Files", "cleanmgr.exe"),
    ("Shell", "cmd.exe"),
    ("Letters", "charmap.exe"),
    ("Magnifier", "magnify.exe"),
    ("Keys", "osk.exe"),
    ("Monitor", "perfmon.exe"),
    ("Registry", "regedt32.exe"),
    ("Console", "mmc.exe"),
    ("Remote", "mstsc.exe"),
    ("Steps", "psr.exe"),
    ("Fonts", "fontview.exe"),
    ("Chatter", "SndVol.exe"),
    ("Memory", "MdSched.exe"),
    ("Drives", "dfrgui.exe"),
    ("Narrator", "Narrator.exe"),
    ("Info", "msinfo32.exe"),
    ("Recovery", "RecoveryDrive.exe"),
    ("Mobility", "mblctr.exe"),
    ("Colour", "dccw.exe"),
    ("Backup", "sdclt.exe"),
    ("Credentials", "credwiz.exe"),
    ("Sync", "mobsync.exe"),
    ("Events", "eventvwr.exe"),
    ("Devices", "DevicePairingWizard.exe"),
    ("Resources", "resmon.exe"),
    ("Tasks", "Taskmgr.exe"),
    ("Panel", "control.exe"),
    ("Startup", "msconfig.exe"),
    ("Sums", "calc.exe"),
];

fn system32() -> String {
    std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()) + r"\System32\"
}

/// The icon of the nth made-up app, fitted to a cell `px` across. A plain square if Windows has no such program.
pub fn face(n: usize, icons: &mut Icons, px: u32) -> Face {
    let file = system32() + PROGRAMS[n % PROGRAMS.len()].1;
    icons.get(&file, px).map_or(Face::Blank, Face::Real)
}

pub fn name(n: usize) -> String {
    let (name, _) = PROGRAMS[n % PROGRAMS.len()];
    if n < PROGRAMS.len() { name.into() } else { format!("{name} {}", n / PROGRAMS.len() + 1) }
}

/// The same time on every picture, so two can be compared.
pub fn status(mic: Mic) -> Status {
    Status {
        mic,
        net: Net::Wired,
        net_words: "Ethernet, connected".into(),
        sound_words: "Speakers, 72".into(),
        sound_muted: false,
        time: "2:45 PM".into(),
        date: "Sat, Dec 26".into(),
        date_long: "Saturday, December 26, 2026".into(),
    }
}

/// `count` apps. The first is our own File Explorer and is pinned with the next three, the third and fourth are
/// closed, and the first is in front: the mockup's own row, with other names.
pub fn view(count: usize, icons: &mut Icons, look: Look, scale: f32, text: TextSize) -> View {
    let px = (crate::scene::ICON * scale).round() as u32;
    let small = (17.0 * scale).round() as u32;
    let apps = (0..count)
        .map(|n| App {
            key: format!("made.{n}"),
            name: if n == 1 { "File Explorer".into() } else { name(n) },
            face: if n == 1 { Face::Ours(Mark::FileExplorer) } else { face(n, icons, px) },
            pinned: n < 4,
            windows: if n == 2 || n == 3 { Vec::new() } else { vec![Win { id: 1000 + n as isize, title: format!("{} window", name(n)) }] },
            front: n == 0,
            wants: false,
        })
        .collect();
    let listener = face(12, icons, small);
    View { apps, status: status(Mic::Listening { app: "Chatter".into(), face: listener, more: 0 }), look, scale, text, pointer: None, pressed: None, start_open: false, rocker_open: false, rocker_front: false, solid: false }
}

/// A plain picture in one colour, for tests that need an icon without asking Windows for one.
pub fn plain(px: u32, colour: [u8; 3]) -> Arc<Picture> {
    Arc::new(Picture { wide: px, tall: px, pixels: [colour[0], colour[1], colour[2], 255].repeat((px * px) as usize) })
}
