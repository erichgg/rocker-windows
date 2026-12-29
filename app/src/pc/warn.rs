//! The one sentence at the top of the page. It only warns about something that has gone on for a while and is still going.

use super::history::{History, Point};
use super::{App, Snapshot, apps::Kind, size};

/// A minute's peak isn't a problem, so memory has to stay this full for this many minutes.
const FULL: f32 = 0.92;
const FULL_MINUTES: usize = 3;
/// Programs start to fail when Windows can't promise any more, even with memory to spare.
const PROMISED: f32 = 0.95;

/// An app that has just opened is still loading.
const LOADING: u32 = 15;
const SHORTEST: u32 = 180;
/// MB. Smaller than this isn't worth his time.
const WORTH_IT: u32 = 500;
const PIECES: usize = 8;
const HOUR: u32 = 60;
/// An app that took less than a tenth of all the memory in the last hour isn't what filled it.
const FILLED: u64 = 10;

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// The app that filled the memory in the last hour, or the one using the most. Its memory and all there is, in bytes.
    Full { app: String, memory: u64, all: u64, why: Why },
    Leak { app: String, growth: Growth },
    /// `most` is false when Windows or what's shared has more, so the sentence doesn't say otherwise.
    Fine { app: String, memory: u64, most: bool },
}

/// What else is known about a PC that's nearly full.
#[derive(Debug, Clone, PartialEq)]
pub enum Why {
    /// It took this much in the last hour, in bytes, and that's what filled the memory.
    LastHour(u64),
    /// This app has grown for hours, and nothing has grown more than it in the last one.
    Growing(String, Growth),
    Unknown,
}

/// MB, and how long it took.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Growth {
    pub from: u32,
    pub to: u32,
    pub minutes: u32,
}

impl Verdict {
    /// The app the sentence is about.
    pub fn app(&self) -> &str {
        match self {
            Verdict::Full { app, .. } | Verdict::Leak { app, .. } | Verdict::Fine { app, .. } => app,
        }
    }

    pub fn is_bad(&self) -> bool {
        !matches!(self, Verdict::Fine { .. })
    }

    pub fn is_full(&self) -> bool {
        matches!(self, Verdict::Full { .. })
    }

    /// The app that keeps growing, and by how much.
    pub fn growing(&self) -> Option<(&str, Growth)> {
        match self {
            Verdict::Leak { app, growth } | Verdict::Full { why: Why::Growing(app, growth), .. } => Some((app, *growth)),
            _ => None,
        }
    }
}

/// "0.4 to 3.1 GB in 12 hours", with one unit when it's the same.
impl std::fmt::Display for Growth {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let hours = (self.minutes + 30) / 60;
        let (from, to) = (size((self.from as u64) << 20), size((self.to as u64) << 20));
        let from = if to.ends_with("GB") { format!("{:.1}", self.from as f64 / 1024.0) } else { from.trim_end_matches(" MB").into() };
        write!(f, "{from} to {to} in {hours} hours")
    }
}

impl std::fmt::Display for Verdict {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            // By how much it has grown for hours is on the right, once he picks it. This line is cut off where the picture's own
            // words start.
            Verdict::Full { app, memory, all, why } => {
                write!(f, "Memory is nearly full. {app} has {}", size(*memory))?;
                let all = *all as f64 / (1u64 << 30) as f64;
                match why {
                    Why::LastHour(more) => write!(f, ", up {} in the last hour.", size(*more)),
                    Why::Growing(who, _) if who == app => write!(f, " of {all:.1}, and it keeps growing."),
                    Why::Growing(who, _) => write!(f, " of {all:.1}. {who} keeps growing."),
                    Why::Unknown => write!(f, " of {all:.1}."),
                }
            }
            Verdict::Leak { app, growth } => write!(f, "{app} keeps growing: {growth}, and it never drops."),
            Verdict::Fine { app, memory, most: true } => write!(f, "{app} is using the most memory, {}.", size(*memory)),
            Verdict::Fine { app, memory, .. } => write!(f, "{app} is using {} of memory.", size(*memory)),
        }
    }
}

/// The app with the most memory that he can do something about, so not Windows or what's shared.
pub fn biggest(now: &Snapshot) -> Option<&App> {
    now.apps.iter().filter(|a| !matches!(a.kind, Kind::Shared | Kind::Windows)).max_by_key(|a| a.using.memory)
}

/// The sentence when nothing's wrong. None when no app is open.
pub fn fine(now: &Snapshot) -> Option<Verdict> {
    let app = biggest(now)?;
    let most = now.apps.iter().all(|a| a.using.memory <= app.using.memory);
    Some(Verdict::Fine { app: app.name.clone(), memory: app.using.memory, most })
}

pub fn verdict(now: &Snapshot, history: &History) -> Verdict {
    let (app, memory) = biggest(now).map_or_else(|| ("Windows".into(), 0), |a| (a.name.clone(), a.using.memory));
    let leaks = now.apps.iter().filter_map(|a| Some((a.name.clone(), leak(&history.of(&a.name))?)));
    let growing = leaks.max_by_key(|(_, g)| g.to.saturating_sub(g.from));
    if nearly_full(now, history) {
        return full(now, history, (app, memory), growing);
    }
    match growing {
        Some((app, growth)) => Verdict::Leak { app, growth },
        None => fine(now).unwrap_or(Verdict::Fine { app, memory, most: true }),
    }
}

/// Which app a full PC is about. The one that took the most in the last hour, when that's what filled the memory. Otherwise the
/// biggest, and the one that has grown for hours beside it, unless something grew more than that one in the last hour. Then
/// naming it would send him to the wrong app.
fn full(now: &Snapshot, history: &History, (app, memory): (String, u64), growing: Option<(String, Growth)>) -> Verdict {
    let all = now.totals.memory;
    let gains = last_hour(now, history);
    let most = gains.iter().max_by_key(|(_, more)| *more);
    if let Some((a, more)) = most && !matches!(a.kind, Kind::Shared | Kind::Windows) && *more >= all / FILLED {
        return Verdict::Full { app: a.name.clone(), memory: a.using.memory, all, why: Why::LastHour(*more) };
    }
    let why = match growing.filter(|(who, _)| most.is_none_or(|(a, _)| a.name == *who)) {
        Some((who, growth)) => Why::Growing(who, growth),
        None => Why::Unknown,
    };
    Verdict::Full { app, memory, all, why }
}

/// How much each app has taken in the last hour, in bytes. One that wasn't open then took all it has. Empty when nothing was
/// written an hour ago, as when the PC was off or asleep.
fn last_hour<'a>(now: &'a Snapshot, history: &History) -> Vec<(&'a App, u64)> {
    let Some(last) = history.moments.last() else { return Vec::new() };
    let since = |m: &&super::history::Moment| last.minute - m.minute;
    let Some(then) = history.moments.iter().find(|m| since(m) <= HOUR).filter(|m| since(m) >= HOUR - 5) else { return Vec::new() };
    let had = |name: &str| {
        let id = history.apps.iter().position(|(n, _)| n == name)? as u32;
        then.apps.iter().find(|a| a.0 == id).map(|a| (a.1.memory as u64) << 20)
    };
    now.apps.iter().map(|a| (a, a.using.memory.saturating_sub(had(&a.name).unwrap_or(0)))).collect()
}

fn nearly_full(now: &Snapshot, history: &History) -> bool {
    let t = &now.totals;
    let full = |used: f32, promised: f32, limit: f32| used >= FULL * t.memory as f32 || limit > 0.0 && promised >= PROMISED * limit;
    let mb = |n: u32| n as f32 * 1048576.0;
    let last = history.moments.iter().rev().take(FULL_MINUTES);
    let recent = last.clone().next().zip(last.clone().last()).is_some_and(|(new, old)| new.minute - old.minute <= 2 * FULL_MINUTES as u32);
    full(t.memory_used as f32, t.promised as f32, t.promise_limit as f32)
        && recent
        && last.clone().count() == FULL_MINUTES
        && last.clone().all(|m| full(mb(m.used), mb(m.promised), mb(m.promise_limit)))
}

/// Has this app grown for hours without giving any back, and is it still growing?
///
/// The time is cut into eight pieces, and it's the least memory in each that counts, so work that comes and goes on top
/// doesn't matter. Loading a game climbs at once and then levels off, a build lets go of what it took, and opening more
/// chats adds processes and not a bigger one. None of those pass.
pub fn leak(points: &[(u32, Point)]) -> Option<Growth> {
    let (last, _) = *points.last()?;
    // An app that was closed for a while started again with nothing.
    let begins = points.windows(2).rposition(|w| w[1].0 - w[0].0 > 60 || (w[1].1.memory as u64) * 2 < w[0].1.memory as u64).map_or(0, |i| i + 1);
    let points = &points[begins..];
    let oldest = points.first()?.0 + if begins > 0 || last - points[0].0 < super::history::DAY - 60 { LOADING } else { 0 };
    let longest = last.checked_sub(oldest)?;
    // The longest stretch it's true for says the most.
    (SHORTEST..=longest).rev().step_by(30).find_map(|minutes| growth(points, last, minutes))
}

fn growth(points: &[(u32, Point)], last: u32, minutes: u32) -> Option<Growth> {
    let from = last - minutes;
    let mut low = [(u32::MAX, u32::MAX, 0u32); PIECES];
    for (minute, p) in points.iter().filter(|p| p.0 >= from) {
        let piece = &mut low[((minute - from) as usize * PIECES / (minutes as usize + 1)).min(PIECES - 1)];
        *piece = (piece.0.min(p.memory), piece.1.min(p.largest), piece.2 + 1);
    }
    if low.iter().any(|p| p.2 < 3) {
        return None;
    }
    let never_drops = low.windows(2).all(|w| w[1].0 as f32 >= w[0].0 as f32 * 0.98);
    let (start, end) = (low[0].0.max(1), low[PIECES - 1].0);
    let grown = end.checked_sub(start)?;
    // Three hours is thin evidence, so it has to be a bigger change.
    let times = if minutes < 360 { 2.0 } else { 1.5 };
    // In every quarter of the time, not all at the start.
    let quarter = |i: usize| (low[2 * i].0 + low[2 * i + 1].0) as f32 / 2.0;
    let steady = (1..4).all(|i| quarter(i) - quarter(i - 1) >= 0.15 * (quarter(3) - quarter(0)));
    let one_process = low[PIECES - 1].1 == 0 || low[PIECES - 1].1.saturating_sub(low[0].1) * 2 >= grown;
    (never_drops && grown >= WORTH_IT && end as f32 >= start as f32 * times && steady && one_process).then(|| {
        let now = points.last().map_or(end, |p| p.1.memory);
        Growth { from: start, to: now, minutes }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pc::history::Moment;
    use crate::pc::{App, Totals, Use};

    /// Minute by minute, from what the app has and what its biggest process has. The small wobble is what real apps do.
    fn line(minutes: u32, memory: impl Fn(u32) -> f32, largest: impl Fn(u32) -> f32) -> Vec<(u32, Point)> {
        let wobble = |i: u32| 1.0 + ((i * 7919 % 13) as f32 - 6.0) / 600.0;
        (0..minutes)
            .map(|i| (1000 + i, Point { memory: (memory(i) * wobble(i)) as u32, largest: (largest(i) * wobble(i)) as u32, ..Point::default() }))
            .collect()
    }

    fn one(minutes: u32, memory: impl Fn(u32) -> f32 + Copy) -> Vec<(u32, Point)> {
        line(minutes, memory, memory)
    }

    #[test]
    fn a_steady_leak_is_found_and_said_plainly() {
        // Quiet for half the day, then 0.4 to 3.1 GB over twelve hours.
        let day = one(1440, |i| if i < 720 { 430.0 } else { 430.0 + (i - 720) as f32 * 3.8 });
        let g = leak(&day).unwrap();
        assert!((400..470).contains(&g.from) && g.to > 3000, "{g:?}");
        assert!((600..=1080).contains(&g.minutes), "{g:?}");
        let said = Verdict::Leak { app: "Discord".into(), growth: Growth { from: 430, to: 3174, minutes: 720 } }.to_string();
        assert_eq!(said, "Discord keeps growing: 0.4 to 3.1 GB in 12 hours, and it never drops.");
        let small = Verdict::Leak { app: "ShareX".into(), growth: Growth { from: 90, to: 640, minutes: 400 } }.to_string();
        assert_eq!(small, "ShareX keeps growing: 90 to 640 MB in 7 hours, and it never drops.");
    }

    #[test]
    fn a_leak_under_work_that_comes_and_goes_is_still_found() {
        let day = one(600, |i| 500.0 + i as f32 * 4.0 + if i % 40 < 12 { 900.0 } else { 0.0 });
        assert!(leak(&day).is_some());
    }

    #[test]
    fn a_leak_is_found_across_a_short_sleep() {
        let mut day = one(700, |i| 400.0 + i as f32 * 4.0);
        day.drain(300..345);
        assert!(leak(&day).is_some());
    }

    #[test]
    fn normal_growth_is_left_alone() {
        let quiet = |what: &str, points: Vec<(u32, Point)>| {
            // At every minute along the way, not only at the end.
            for end in (1..=points.len()).step_by(5) {
                assert_eq!(leak(&points[..end]), None, "{what}, after {end} minutes");
            }
        };
        quiet("a game loading", one(600, |i| (i as f32 * 3000.0).min(9000.0)));
        quiet("a game that loads and then creeps up", one(600, |i| (i as f32 * 3000.0).min(8000.0) + i as f32 * 2.5));
        quiet("a build every half hour", one(900, |i| 200.0 + if i % 30 < 14 { (i % 30) as f32 * 500.0 } else { 0.0 }));
        quiet("one long build", one(600, |i| if i < 170 { 300.0 + i as f32 * 60.0 } else { 300.0 }));
        quiet("an app that fills its cache and levels off", one(900, |i| 400.0 + (i as f32 * 12.0).min(1500.0)));
        quiet("an app that's just big", one(1440, |_| 9000.0));
        quiet("small growth", one(1440, |i| 100.0 + i as f32 * 0.25));
        // Twelve more chats over the day, 400 MB each, none of them growing.
        quiet("more and more chats", line(900, |i| 1200.0 + (i / 75) as f32 * 400.0, |_| 420.0));
        // Tabs opened through the evening, and closed at the end of it.
        quiet("a browser", line(500, |i| 700.0 + (i / 20) as f32 * 120.0, |i| 300.0 + (i / 100) as f32 * 40.0));
        quiet("closed and opened again", one(700, |i| if i < 350 { 2500.0 } else { 600.0 + ((i - 350) as f32 * 40.0).min(1000.0) }));
    }

    fn pc(used: u32, app: u32) -> Snapshot {
        let app = App {
            id: "Build workspace".into(),
            name: "Build workspace".into(),
            kind: Kind::Agents,
            using: Use { memory: (app as u64) << 20, ..Use::default() },
            largest: 0,
            program: None,
            parts: Vec::new(),
        };
        let totals = Totals { memory: 16 << 30, memory_used: (used as u64) << 20, promised: 12 << 30, promise_limit: 24 << 30, ..Totals::default() };
        Snapshot { totals, jobs: Vec::new(), apps: vec![app] }
    }

    fn past(used: &[u32]) -> History {
        let at = |(i, used): (usize, &u32)| Moment { minute: 1000 + i as u32, used: *used, promised: 12 << 10, promise_limit: 24 << 10, ..Moment::default() };
        History { moments: used.iter().enumerate().map(at).collect(), ..History::default() }
    }

    #[test]
    fn nearly_full_has_to_last() {
        let (high, low) = (15 * 1024, 10 * 1024);
        let bad = verdict(&pc(high, 7680), &past(&[low, high, high, high]));
        assert_eq!(bad.to_string(), "Memory is nearly full. Build workspace has 7.5 GB of 16.0.");
        assert!(bad.is_bad() && bad.app() == "Build workspace");
        for (what, now, before) in [
            ("a build's peak", high, vec![low, low, high]),
            ("it's over", low, vec![high, high, high]),
            ("no history yet", high, vec![]),
            ("sustained use below the warning threshold", 13926, vec![13926; 9]),
        ] {
            assert!(!verdict(&pc(now, 7680), &past(&before)).is_bad(), "{what}");
        }
        assert_eq!(verdict(&pc(low, 3584), &past(&[low])).to_string(), "Build workspace is using the most memory, 3.5 GB.");
    }

    /// Ten hours on a PC of 16 GB that's nearly full at the end of them. Each app has a line of memory in MB, by the minute.
    fn full_pc(apps: &[(&str, Kind, &dyn Fn(u32) -> f32)]) -> (Snapshot, History) {
        let lines: Vec<_> = apps.iter().map(|(_, _, memory)| line(600, memory, memory)).collect();
        let at = |i: usize| Moment {
            minute: 1000 + i as u32, used: 15 * 1024, promised: 12 << 10, promise_limit: 24 << 10,
            apps: lines.iter().enumerate().filter(|(_, l)| l[i].1.memory > 0).map(|(n, l)| (n as u32, l[i].1)).collect(), ..Moment::default()
        };
        let mut now = pc(15 * 1024, 0);
        let blank = now.apps.remove(0);
        now.apps = apps.iter().zip(&lines).map(|((name, kind, _), l)| App {
            id: (*name).into(), name: (*name).into(), kind: *kind, using: Use { memory: (l[599].1.memory as u64) << 20, ..Use::default() }, ..blank.clone()
        }).collect();
        (now, History { moments: (0..600).map(at).collect(), apps: apps.iter().map(|(n, k, _)| ((*n).into(), *k)).collect(), ..History::default() })
    }

    fn says(apps: &[(&str, Kind, &dyn Fn(u32) -> f32)]) -> (String, Option<String>) {
        let (now, before) = full_pc(apps);
        let bad = verdict(&now, &before);
        assert!(bad.is_full(), "{bad}");
        (bad.to_string(), bad.growing().map(|(who, _)| who.into()))
    }

    /// From 0.4 to 2.7 GB in ten hours, so 240 MB in the last one.
    fn climbs(i: u32) -> f32 {
        400.0 + i as f32 * 4.0
    }

    /// Takes this many MB over the last 40 minutes.
    fn jumps(from: f32, by: f32) -> impl Fn(u32) -> f32 {
        move |i| from + by * i.saturating_sub(560) as f32 / 39.0
    }

    #[test]
    fn a_full_pc_names_the_app_that_filled_it() {
        // One app took 5 GB in the last hour, and another has crept up all day. It's the first that filled it.
        let (said, growing) = says(&[("Build workspace", Kind::Agents, &jumps(2560.0, 5120.0)), ("Discord", Kind::App, &climbs)]);
        assert_eq!(said, "Memory is nearly full. Build workspace has 7.4 GB, up 4.9 GB in the last hour.");
        assert_eq!(growing, None, "and nothing points at the other");
        // It doesn't have to be the biggest, and one that opened in the last hour took all it has.
        let (said, _) = says(&[("Build workspace", Kind::Agents, &|_| 7680.0), ("A game", Kind::App, &|i| if i < 570 { 0.0 } else { 6144.0 })]);
        assert_eq!(said, "Memory is nearly full. A game has 6.0 GB, up 6.0 GB in the last hour.");
    }

    #[test]
    fn a_full_pc_names_a_slow_climber_when_nothing_grew_more() {
        let (said, growing) = says(&[("Build workspace", Kind::Agents, &|_| 7680.0), ("Discord", Kind::App, &climbs)]);
        assert!(said.starts_with("Memory is nearly full. Build workspace has 7.") && said.ends_with(" of 16.0. Discord keeps growing."), "{said}");
        assert_eq!(growing.as_deref(), Some("Discord"));
        // The biggest one can be the one that's growing, and then it's named once.
        let (said, _) = says(&[("Discord", Kind::App, &climbs), ("Steam", Kind::App, &|_| 900.0)]);
        assert!(said.starts_with("Memory is nearly full. Discord has 2.") && said.ends_with(" of 16.0, and it keeps growing."), "{said}");
    }

    #[test]
    fn a_full_pc_doesnt_blame_an_app_that_isnt_why() {
        // This one took 700 MB, which didn't fill 16 GB. But it's more than the climber took, so neither is named.
        let (said, growing) = says(&[("Build workspace", Kind::Agents, &|_| 7680.0), ("Discord", Kind::App, &climbs), ("Firefox", Kind::App, &jumps(900.0, 700.0))]);
        assert!(said.starts_with("Memory is nearly full. Build workspace has 7.") && said.ends_with(" of 16.0."), "{said}");
        assert_eq!(growing, None);
        // The same when it's Windows, which he can't close.
        let (said, growing) = says(&[("Build workspace", Kind::Agents, &|_| 7680.0), ("Discord", Kind::App, &climbs), ("Windows", Kind::Windows, &jumps(2000.0, 4000.0))]);
        assert!(said.starts_with("Memory is nearly full. Build workspace has 7.") && said.ends_with(" of 16.0."), "{said}");
        assert_eq!(growing, None);
        // Nothing was written an hour ago, so nobody knows what happened in it.
        let (now, mut before) = full_pc(&[("Build workspace", Kind::Agents, &jumps(2560.0, 5120.0))]);
        before.moments.drain(..580);
        let said = verdict(&now, &before).to_string();
        assert!(said.ends_with(" of 16.0."), "{said}");
    }

    #[test]
    fn running_out_of_promises_counts_as_full() {
        let mut now = pc(10240, 4096);
        now.totals.promised = 23 << 30;
        let mut before = past(&[10240; 4]);
        before.moments.iter_mut().for_each(|m| m.promised = 23 << 10);
        assert!(verdict(&now, &before).is_bad());
    }
}
