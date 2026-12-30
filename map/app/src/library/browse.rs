//! Sidebar groups. Counts describe the result after choosing a group.
//! Under "Most used today", the top six are picked and ordered by deliberate uses today,
//! and their displayed right-hand count states uses today so heading, order, and number agree.
use super::*;
use std::cmp::Reverse;

pub(super) const FOLD: i32 = 8;
pub(super) const TODAY: i32 = 9;
pub(super) const MISSES: i32 = 10;

#[derive(Default)]
pub(super) struct Browse {
    pub text: String,
    pub order: i32,
    pub quick: i32,
    folded: [u8; 3],
    more: bool,
}

#[derive(Default)]
struct Activity { today: u32, newest: i64, waiting: bool, unrecorded: bool, used: bool }

// One color per family, dark theme then light. None reads as amber, blue, or
// red, which say how something stands. Dates have no subject, so they're gray.
const GRAY: usize = 0;
const CODE: usize = 1;
const ART: usize = 2;
const SOUND: usize = 3;
const LAND: usize = 4;
const WORDS: usize = 5;
const PEOPLE: usize = 6;
const PALETTE: [(u32, u32); 7] = [
    (0xadaeb2, 0x6b6d72), // gray: anything else
    (0x4fd2c7, 0x006663), // teal: computing
    (0xb286f8, 0x5827b1), // violet: design, pictures, and games
    (0xf682d3, 0x9d1869), // magenta: sound and video
    (0x68d774, 0x0c571c), // green: places and nature
    (0xd4eb7b, 0x61720e), // lime: writing and research
    (0xedcef7, 0x9947a6), // orchid: people and work
];

/// The words that place a subject, whole words only: "workplace" isn't "work" and "roadmap" isn't "map".
const SUBJECTS: &[(usize, &str, &[&str])] = &[
    (CODE, "code-xml", &["software", "code", "coding", "programming", "computer", "computers", "computing", "windows", "frontend", "backend", "web", "app", "apps", "testing"]),
    (CODE, "square-terminal", &["developer", "developers", "tool", "tools", "tooling", "terminal", "keyboard", "pc"]),
    (CODE, "workflow", &["automation", "agent", "agents", "ai", "model", "models", "workflow", "workflows"]),
    (CODE, "search-code", &["search", "searching", "retrieval", "indexing"]),
    (CODE, "database", &["data", "database", "databases", "storage", "backup", "backups"]),
    (CODE, "network", &["network", "networks", "networking", "internet"]),
    (CODE, "shield", &["security", "privacy"]),
    (ART, "palette", &["design", "graphic", "graphics", "picture", "pictures", "image", "images", "art", "animation", "color", "colors", "colour", "colours", "3d", "interface", "interfaces"]),
    (ART, "camera", &["photo", "photos", "photography"]),
    (ART, "printer", &["print", "printing"]),
    (ART, "type", &["typography", "font", "fonts"]),
    (ART, "boxes", &["game", "games", "gaming", "gameplay", "mod", "mods", "modding", "minecraft"]),
    (SOUND, "headphones", &["audio", "sound", "sounds", "video", "videos", "voice", "voices", "music", "speech"]),
    (SOUND, "radio", &["spatial", "radio", "broadcast"]),
    (LAND, "map", &["map", "maps", "navigation", "place", "places", "nature", "land", "forest", "forests", "water", "animal", "animals", "geography"]),
    (LAND, "sailboat", &["sailing", "sail", "sea"]),
    (LAND, "cloud-sun", &["weather", "climate"]),
    (LAND, "tram-front", &["transport", "transit", "travel"]),
    (LAND, "battery", &["energy", "battery", "batteries"]),
    (LAND, "boxes", &["material", "materials"]),
    (WORDS, "pen-line", &["writing", "editing", "research", "learning", "reading", "rivals", "history"]),
    (PEOPLE, "accessibility", &["people", "person", "team", "teams", "work", "workplace", "career", "careers", "community", "communities", "accessibility", "football", "players"]),
];

/// The first word that's known decides, so "Software design" is computing and "Graphic design" is design.
fn subject(name: &str) -> (usize, &'static str) {
    name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).find_map(|w| {
        let w = w.to_lowercase();
        SUBJECTS.iter().find(|s| s.2.contains(&w.as_str())).map(|s| (s.0, s.1))
    }).unwrap_or((GRAY, "hash"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_subject_has_the_color_of_what_it_is_about() {
        for (family, names) in [
            // The first line of each is what the Library's own list says today.
            (CODE, &["Search and indexing", "Windows and this PC", "AI agents and models", "Local models", "Privacy and security", "Testing and release",
                "Software design", "Networks", "Data storage", "Automation", "How networks work", "Keyboard navigation", "Developer tools"][..]),
            (ART, &["Design and accessibility", "Minecraft bases", "Mods and maps", "What makes games good",
                "Graphic design", "Photography", "Color science", "Pictures", "Printing", "Typography"]),
            (SOUND, &["Sound and voice", "Audio and video", "Spatial audio", "Video"]),
            (LAND, &["Land, forest, and water", "Animals, people, and art", "Maps and navigation", "Places", "Weather", "Energy", "Sailing", "Public transport", "Materials"]),
            (WORDS, &["Writing", "Learning and puzzles", "Rocker's rivals", "Research", "Writing and editing", "Research data"]),
            (PEOPLE, &["Online communities", "Football matchday", "Football players and ball", "People", "Work", "WORK AND CAREER", "Workplace", "Accessibility"]),
            // A known word inside another word says nothing.
            (GRAY, &["Private", "", "Roadmap", "Steam", "Homework", "Fingerprints", "Replacement parts", "Barcodes", "Stools", "Signature", "Party", "Autographs", "Seasons", "Miscellany"]),
        ] {
            for n in names { assert_eq!(subject(n).0, family, "{n}") }
        }
        // A word has one home, or the order of the list would decide.
        let mut all: Vec<_> = SUBJECTS.iter().flat_map(|s| s.2).collect();
        let n = all.len();
        all.sort(); all.dedup();
        assert_eq!(all.len(), n);
        let icons = include_str!("../../ui/library-icons.slint");
        for s in SUBJECTS { assert!(icons.contains(&format!("name == \"{}\"", s.1)), "no icon {}", s.1) }
    }

    /// Where a color sits, so that distance means how different two look.
    fn lab(v: u32) -> [f32; 3] {
        let [r, g, b] = crate::look::rgb(v).map(|v| { let v = v as f32 / 255.; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } });
        let l = (0.41222147 * r + 0.53633254 * g + 0.05144599 * b).cbrt();
        let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
        let s = (0.08830246 * r + 0.28171884 * g + 0.6299787 * b).cbrt();
        [0.21045426 * l + 0.7936178 * m - 0.004072047 * s, 1.9779985 * l - 2.4285922 * m + 0.4505937 * s, 0.025904037 * l + 0.78277177 * m - 0.80867577 * s]
    }
    fn apart(a: u32, b: u32) -> f32 { let (a, b) = (lab(a), lab(b)); (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt() }

    #[test]
    fn subject_colors_differ_and_leave_status_colors_alone() {
        use crate::look::{FAIL, WAIT, WORK};
        // Amber, blue, and red: the dark theme's, then the light one's, as the pictures of it use them.
        for (light, status) in [(false, [WAIT, WORK, FAIL]), (true, [0x9b5200, 0x1965c7, 0xc42b2e])] {
            let of = |i: usize| if light { PALETTE[i].1 } else { PALETTE[i].0 };
            for i in 0..PALETTE.len() {
                for s in status { assert!(apart(of(i), s) > 0.12, "{:06x} is too near {s:06x}", of(i)) }
                for j in 0..i { assert!(apart(of(i), of(j)) > 0.095, "{:06x} is too near {:06x}", of(i), of(j)) }
            }
        }
    }
}

impl Browse {
    pub fn fold(&mut self, by: i32, id: i32) {
        if id == 2 { self.more = !self.more }
        else if (0..2).contains(&id) { self.folded[by as usize] ^= 1 << id }
    }

    pub fn visible(&self, desk: &Desk, by: i32, ids: &[u32], lines: &[Place], opens: Option<&super::loans::Log>) -> Vec<Place> {
        let what = by + SUBJECT;
        let mut stats = HashMap::<i32, Activity>::new();
        let today = data::midnight(desk.now, 0);
        for q in ids.iter().map(|i| desk.piece(*i)) {
            let key = match what { SUBJECT => q.subject as i32, PROJECT => q.project as i32, _ => q.month };
            let g = stats.entry(key).or_default();
            // In Usage the numbers are the same opens as the rows'.
            g.today += opens.map_or_else(|| q.used().meant(0), |l| l.of(q.id, today).len() as u32);
            g.newest = g.newest.max(q.date());
            g.waiting |= q.finds[1] > 0;
            g.unrecorded |= no_record(q);
            g.used |= q.used().meant(2) > 0;
        }
        let needle = self.text.trim().to_lowercase();
        let mut rows: Vec<_> = lines.iter().filter(|p| p.what == what && p.count > 0).filter_map(|p| {
            let a = stats.get(&p.id)?;
            let ok = match self.quick { 1 => a.today > 0, 2 => a.waiting, 3 => a.unrecorded, 4 => a.used, _ => true };
            let name = p.name.to_lowercase();
            (ok && name.contains(&needle)).then_some((p, a, name))
        }).collect();
        rows.sort_by(|(p, a, n), (q, b, m)| {
            let order = match self.order {
                1 => n.cmp(m),
                2 => b.newest.cmp(&a.newest),
                3 => q.count.cmp(&p.count),
                _ if what == MONTH => q.id.cmp(&p.id),
                _ => Reverse((a.today, p.count)).cmp(&Reverse((b.today, q.count))),
            };
            order.then_with(|| n.cmp(m)).then(p.id.cmp(&q.id))
        });
        let noun = if desk.books.local.is_some() && what==PROJECT {"folders"} else {["subjects", "projects", "dates"][by as usize]};
        let mut out = Vec::new();
        let all = !needle.is_empty() || self.quick != 0 || self.order != 0 || what == MONTH;
        let busy = rows.iter().take_while(|r| r.1.today > 0).count();
        let show_today = !all && busy > 0;
        let n = if all { rows.len() } else { rows.len().min(6).min(if busy > 0 { busy } else { 6 }) };
        let (top, tail) = rows.split_at(n);
        let title = if all && what==PROJECT && desk.books.local.is_some() {"Folders"} else if all { ["Subjects", "Projects", "Dates"][by as usize] } else if busy > 0 { if opens.is_some() { "Most opened today" } else { "Most used today" } } else { "Most items" };
        // The log says itself that some may be missing, under the tabs.
        let counted = desk.books.counted || opens.is_some();
        let (one, more_of) = if opens.is_some() { ("open", "opens") } else { ("use", "uses") };
        let format_row = |p: &Place, a: &Activity, today_badge: bool| {
            let mut row = p.clone();
            let items = many(p.count as i64, "item", "items");
            if today_badge {
                let plus = if counted { "" } else { "+" };
                row.badge = format!("{}{plus}", number(a.today as i64)).into();
                let least = if counted { "" } else { "at least " };
                let uses = if a.today == 1 { one } else { more_of };
                row.tip = format!("{} · {least}{} {uses} today · {items}", p.name, number(a.today as i64)).into();
            } else {
                row.badge = number(p.count as i64).into();
                row.tip = if a.today > 0 {
                    format!("{} · {items} · {} today", p.name, number(a.today as i64)).into()
                } else {
                    format!("{} · {items}", p.name).into()
                };
            }
            row
        };
        let mut section = |id: i32, label: &str, open: bool, v: Vec<Place>| {
            if v.is_empty() { return }
            out.push(Place { what: FOLD, id, name: label.into(), count: v.len() as i32, badge: number(v.len() as i64).into(), on: open, logo: -1, ..Default::default() });
            if open { out.extend(v) }
        };
        let bits = self.folded[by as usize];
        section(0, title, bits & 1 == 0 || !needle.is_empty(), top.iter().map(|(p, a, _)| format_row(p, a, show_today)).collect());
        section(1, &format!("Other {noun}"), bits & 2 != 0, tail.iter().map(|(p, a, _)| format_row(p, a, false)).collect());
        if rows.is_empty() {
            out.push(Place { name: format!("No matching {noun}").into(), ..Default::default() });
        }
        let more: Vec<_> = lines.iter().filter(|p| matches!(p.what, ASIDE | NEW | KIND)).cloned().collect();
        if !more.is_empty() && opens.is_none() && needle.is_empty() && lines.iter().any(|p| p.what == GO && p.on && p.id == USED) {
            out.push(Place { what: FOLD, id: 2, name: "Kinds and visibility".into(), count: -1, on: self.more, ..Default::default() });
            if self.more {
                out.extend(more.into_iter().map(|mut p| {
                    if p.count >= 0 { p.badge = number(p.count as i64).into(); }
                    p
                }));
            }
        }
        for p in out.iter_mut().filter(|p| matches!(p.what, SUBJECT | MONTH)) {
            let (family, icon) = if p.what == MONTH { (GRAY, "calendar-days") } else { subject(&p.name) };
            p.letter = icon.into();
            let color = |v| { let [r, g, b] = crate::look::rgb(v); slint::Color::from_rgb_u8(r, g, b) };
            (p.tint, p.light_tint) = (color(PALETTE[family].0), color(PALETTE[family].1));
        }
        out
    }
}
