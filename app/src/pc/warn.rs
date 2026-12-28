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

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// The app using the most, its memory, and all there is, in bytes.
    Full { app: String, memory: u64, all: u64 },
    Leak { app: String, growth: Growth },
    /// `most` is false when Windows or what's shared has more, so the sentence doesn't say otherwise.
    Fine { app: String, memory: u64, most: bool },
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
}

impl std::fmt::Display for Verdict {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Verdict::Full { app, memory, all } => {
                write!(f, "Memory is nearly full. {app} has {} of {:.1}.", size(*memory), *all as f64 / (1u64 << 30) as f64)
            }
            Verdict::Leak { app, growth: g } => {
                let hours = (g.minutes + 30) / 60;
                // "0.4 to 3.1 GB", with one unit when it's the same.
                let (from, to) = (size((g.from as u64) << 20), size((g.to as u64) << 20));
                let from = if to.ends_with("GB") { format!("{:.1}", g.from as f64 / 1024.0) } else { from.trim_end_matches(" MB").into() };
                write!(f, "{app} keeps growing: {from} to {to} in {hours} hours, and it never drops.")
            }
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
    if nearly_full(now, history) {
        return Verdict::Full { app, memory, all: now.totals.memory };
    }
    let leaks = now.apps.iter().filter_map(|a| Some((a, leak(&history.of(&a.name))?)));
    match leaks.max_by_key(|(_, g)| g.to - g.from) {
        Some((a, growth)) => Verdict::Leak { app: a.name.clone(), growth },
        None => fine(now).unwrap_or(Verdict::Fine { app, memory, most: true }),
    }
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

    #[test]
    fn running_out_of_promises_counts_as_full() {
        let mut now = pc(10240, 4096);
        now.totals.promised = 23 << 30;
        let mut before = past(&[10240; 4]);
        before.moments.iter_mut().for_each(|m| m.promised = 23 << 10);
        assert!(verdict(&now, &before).is_bad());
    }
}
