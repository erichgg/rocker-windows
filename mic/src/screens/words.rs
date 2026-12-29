//! What the icon, the panel, and the row say. Every sentence is worked out here from what's known, so none can say more
//! than that. "Gets silence" is only for an app where the device itself does the muting.

use std::time::{Duration, SystemTime};

use crate::{App, Hears, Mic, Now, State};

/// The icon by the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Face {
    /// Red: something hears him, or it isn't as muted as he asked for.
    Live,
    /// Grey: it's on, and nobody is listening.
    On,
    /// Crossed out: muted for every app.
    Muted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Good,
    Bad,
    Muted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dot {
    Listening,
    Open,
    Closed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub name: String,
    pub says: String,
    pub dot: Dot,
    /// The program file, for the app's own picture.
    pub program: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Words {
    pub face: Face,
    pub tone: Tone,
    /// The microphone is drawn crossed out, and the button unmutes.
    pub muted: bool,
    pub head: String,
    pub sub: String,
    pub lines: Vec<Line>,
    pub button: &'static str,
    /// What "muted" covers on these microphones, for the page behind the "?".
    pub covers: &'static str,
}

/// Muted for every app. With nothing plugged in, it's whether the next one will be.
pub fn muted(now: &Now) -> bool {
    now.all_muted() && (!now.mics.is_empty() || now.mute_all)
}

/// `clock` turns a moment into "14:02".
pub fn words(now: &Now, at: SystemTime, clock: &dyn Fn(SystemTime) -> String) -> Words {
    let muted = muted(now);
    let hear: Vec<&App> = now.apps.iter().filter(|a| now.hears(a) == Hears::Yes).collect();
    let undone = now.mics.iter().filter_map(|m| m.undone).max();
    let (tone, head, sub) = if let Some(wrong) = &now.wrong {
        (Tone::Bad, "Not sure right now".to_string(), wrong.clone())
    } else if now.unread > 0 || now.mics.iter().any(|m| m.muted.is_none()) {
        (Tone::Bad, "Not sure right now".into(), "Windows can’t check every mic".into())
    } else if now.mics.is_empty() {
        (if muted { Tone::Muted } else { Tone::Good }, "No mic plugged in".into(), if muted { "One you plug in starts muted" } else { "" }.into())
    } else if muted {
        let sub = match undone {
            Some(when) => format!("Something unmuted it for a moment at {}", clock(when)),
            None if sure(now) => "Apps get silence until you unmute".into(),
            None => "Apps should get silence until you unmute".into(),
        };
        (Tone::Muted, muted_head(now).into(), sub)
    } else if now.mute_all && undone.is_some() {
        (Tone::Bad, "Something unmuted your mic".into(), "Windows doesn't say what did it".into())
    } else {
        match hear.len() {
            0 if now.apps.iter().any(|a| now.hears(a) == Hears::DiscordUnknown) => {
                let sub = match now.discord_was {
                    Some(true) => "Open its window to see if you still are",
                    Some(false) => "Open its window to see if you are now",
                    None => "Open its window to see if you're muted",
                };
                (Tone::Good, now.about_discord().unwrap_or_default().into(), sub.into())
            }
            0 if now.apps.iter().any(|a| now.hears(a) == Hears::MutedInDiscord) => (Tone::Good, "You're muted in Discord".into(), on(now)),
            0 => (Tone::Good, "Nobody's listening".into(), on(now)),
            1 => (Tone::Bad, "1 app is listening".into(), on(now)),
            n => (Tone::Bad, format!("{n} apps are listening"), on(now)),
        }
    };
    let face = match tone {
        _ if muted => Face::Muted,
        Tone::Bad => Face::Live,
        _ => Face::On,
    };
    Words { face, tone, muted, head, sub, lines: now.apps.iter().map(|a| line(now, a, at)).collect(), button: if muted { "Unmute" } else { "Mute all mics" }, covers: covers(now) }
}

/// Use this after the mute has been read back. The sign and panel promise the same thing.
pub(crate) fn muted_head(now: &Now) -> &'static str {
    if now.mics.is_empty() { "No mic plugged in" } else if sure(now) { "Muted everywhere" } else { "Muted in Windows" }
}

fn covers(now: &Now) -> &'static str {
    if sure(now) {
        "Muted covers every app that gets the mic from Windows. Only unplugging it covers everything."
    } else {
        "If Windows mutes a mic in software, an app with exclusive access could still hear you. Only unplugging it covers everything."
    }
}

/// Every device does its own muting, so it's silence for everyone who asks Windows.
fn sure(now: &Now) -> bool {
    now.mics.iter().all(|m| m.mutes_itself == Some(true))
}

fn line(now: &Now, app: &App, at: SystemTime) -> Line {
    let (says, dot) = match (app.state, now.hears(app)) {
        (State::Closed, _) => ("Mic closed".into(), Dot::Closed),
        (State::Open, _) => ("Open, not listening".into(), Dot::Open),
        (State::Listening, Hears::MutedInDiscord) => ("Muted in Discord".into(), Dot::Open),
        (State::Listening, Hears::DiscordUnknown) => {
            let was = match now.discord_was {
                Some(true) => "Was muted in Discord",
                Some(false) => "Wasn't muted in Discord",
                None => "Mic open",
            };
            (was.into(), Dot::Open)
        }
        (State::Listening, Hears::Silence) => ("Gets silence".into(), Dot::Open),
        (State::Listening, Hears::ProbablySilence) => ("Should get silence".into(), Dot::Open),
        (State::Listening, _) => (app.since.and_then(|s| at.duration_since(s).ok()).and_then(long).map_or("Listening".into(), |l| format!("Listening, {l}")), Dot::Listening),
    };
    Line { name: app.name.clone(), says, dot, program: app.program.clone() }
}

/// None for less than a minute.
fn long(time: Duration) -> Option<String> {
    match time.as_secs() / 60 {
        0 => None,
        m if m < 60 => Some(format!("{m} min")),
        m if m % 60 == 0 => Some(format!("{} h", m / 60)),
        m => Some(format!("{} h {} min", m / 60, m % 60)),
    }
}

/// "Realtek" out of "Realtek(R) Audio", for a line that's short of room.
fn short(mic: &Mic) -> String {
    let mut name = mic.by.replace("(R)", "").replace("(TM)", "").replace('\u{ae}', "");
    for end in [" Hands-Free", " - Find My", " Audio Device", " Audio"] {
        if let Some(cut) = name.trim_end().strip_suffix(end) {
            name = cut.to_string();
        }
    }
    let name = name.trim();
    if name.is_empty() { mic.name.clone() } else { name.to_string() }
}

/// Which microphones are on.
fn on(now: &Now) -> String {
    let live: Vec<&Mic> = now.mics.iter().filter(|m| m.muted != Some(true)).collect();
    match (live.len(), now.mics.len()) {
        (1, 1) if short(live[0]).to_lowercase().contains("mic") => format!("{} is on", short(live[0])),
        (1, 1) => format!("{} mic is on", short(live[0])),
        (n, all) if n == all => format!("{n} mics are on"),
        (n, all) => format!("{n} of {all} mics {} on", if n == 1 { "is" } else { "are" }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Link;

    fn mic(muted: Option<bool>, itself: bool) -> Mic {
        Mic { id: "a".into(), name: "Microphone".into(), by: "Realtek(R) Audio".into(), link: Link::BuiltIn, muted, mutes_itself: Some(itself), undone: None }
    }

    fn app(name: &str, state: State) -> App {
        App { key: name.into(), name: name.into(), program: None, state, since: None, on: vec!["a".into()], shared: false }
    }

    fn say(now: &Now) -> Words {
        words(now, SystemTime::now(), &|_| "14:02".into())
    }

    fn now(muted: bool, apps: &[(&str, State)]) -> Now {
        Now { mics: vec![mic(Some(muted), true)], apps: apps.iter().map(|(n, s)| app(n, *s)).collect(), mute_all: muted, ..Default::default() }
    }

    #[test]
    fn an_open_discord_stream_alone_doesnt_turn_the_icon_or_lights_red() {
        let mut n = now(false, &[("Discord", State::Listening)]);
        n.apps[0].program = Some(r"D:\Apps\DISCORD.exe".into());
        assert_eq!(n.hears(&n.apps[0]), Hears::DiscordUnknown);
        let w = say(&n);
        assert_eq!((w.face, w.tone, w.lines[0].dot), (Face::On, Tone::Good, Dot::Open));
        assert_eq!(w.head, "Discord has the mic open");
        assert!(w.sub.contains("Open its window"));
        n.discord = Some(true);
        let w = say(&n);
        assert_eq!((w.face, w.tone, w.head.as_str(), w.lines[0].says.as_str(), w.lines[0].dot), (Face::On, Tone::Good, "You're muted in Discord", "Muted in Discord", Dot::Open));
        n.discord = Some(false);
        let w = say(&n);
        assert_eq!((w.face, w.tone, w.head.as_str(), w.lines[0].dot), (Face::Live, Tone::Bad, "1 app is listening", Dot::Listening));
        n.discord = None;
        for (was, head, line) in [(true, "You were muted in Discord", "Was muted in Discord"), (false, "You weren't muted in Discord", "Wasn't muted in Discord")] {
            n.discord_was = Some(was);
            let w = say(&n);
            assert_eq!((w.face, w.tone, w.head.as_str(), w.lines[0].says.as_str(), w.lines[0].dot), (Face::On, Tone::Good, head, line, Dot::Open));
        }
        // Two of them, and either could be the one that's muted.
        n.apps.push(n.apps[0].clone());
        assert!(n.discord_listening().is_none());
        n.apps.pop();
        n.apps.push(app("Recorder", State::Listening));
        let w = say(&n);
        assert_eq!((w.face, w.head.as_str()), (Face::Live, "1 app is listening"));
        assert_eq!(n.hears(&n.apps[1]), Hears::Yes);
        n.apps[0].program = Some(r"D:\Apps\NotDiscord.exe".into());
        assert_eq!(n.hears(&n.apps[0]), Hears::Yes);
    }

    #[test]
    fn the_mockups_three_panels() {
        let w = say(&now(false, &[("T3 Code", State::Open), ("Discord", State::Closed)]));
        assert_eq!((w.face, w.tone, w.head.as_str(), w.sub.as_str(), w.button), (Face::On, Tone::Good, "Nobody's listening", "Realtek mic is on", "Mute all mics"));
        assert_eq!(w.lines.iter().map(|l| l.says.as_str()).collect::<Vec<_>>(), ["Open, not listening", "Mic closed"]);
        let mut two = now(false, &[("EA SPORTS FC", State::Listening), ("Discord", State::Listening)]);
        two.apps[0].since = Some(SystemTime::now() - Duration::from_secs(12 * 60 + 5));
        let w = say(&two);
        assert_eq!((w.face, w.head.as_str(), w.lines[0].says.as_str(), w.lines[1].says.as_str()), (Face::Live, "2 apps are listening", "Listening, 12 min", "Listening"));
        let w = say(&now(true, &[("Discord", State::Listening), ("Epic Games", State::Closed)]));
        assert_eq!((w.face, w.head.as_str(), w.sub.as_str(), w.button), (Face::Muted, "Muted everywhere", "Apps get silence until you unmute", "Unmute"));
        assert_eq!((w.lines[0].says.as_str(), w.lines[1].says.as_str()), ("Gets silence", "Mic closed"));
    }

    #[test]
    fn it_never_promises_more_than_it_knows() {
        let mut n = now(true, &[("Discord", State::Listening)]);
        n.mics[0].mutes_itself = Some(false);
        let w = say(&n);
        assert_eq!((w.sub.as_str(), w.lines[0].says.as_str()), ("Apps should get silence until you unmute", "Should get silence"));
        assert!(w.covers.contains("could still hear you") && say(&now(true, &[])).covers.starts_with("Muted covers every app"));
        for hardware in [Some(false), None] {
            n.mics[0].mutes_itself = hardware;
            assert_eq!(say(&n).head, "Muted in Windows");
            assert!(say(&n).covers.contains("exclusive access"));
            n.mics.push(mic(Some(true), true));
            assert_eq!(say(&n).head, "Muted in Windows");
            n.mics.pop();
        }
        for broken in [Now { mics: vec![mic(None, true)], ..now(true, &[]) }, Now { unread: 1, ..now(true, &[]) }, Now { wrong: Some("x".into()), ..now(true, &[]) }, Now { mics: vec![mic(None, true)], unread: 1, ..now(true, &[]) }] {
            let w = say(&broken);
            assert_eq!((w.face, w.muted, w.head.as_str()), (Face::Live, false, "Not sure right now"));
        }
    }

    #[test]
    fn an_unmute_by_something_else_is_red_at_once() {
        let mut n = now(true, &[]);
        n.mics[0] = Mic { muted: Some(false), undone: Some(SystemTime::now()), ..n.mics[0].clone() };
        assert_eq!((say(&n).face, say(&n).head.as_str(), say(&n).button), (Face::Live, "Something unmuted your mic", "Mute all mics"));
        n.mics[0].muted = Some(true);
        assert_eq!(say(&n).sub, "Something unmuted it for a moment at 14:02");
    }

    #[test]
    fn no_microphone_isnt_a_promise_either() {
        assert_eq!(say(&Now::default()).head, "No mic plugged in");
        assert!(!muted(&Now::default()) && muted(&Now { mute_all: true, ..Default::default() }));
    }

    #[test]
    fn times_and_names_are_short() {
        let t = |m: u64| long(Duration::from_secs(m * 60));
        assert_eq!([t(0), t(1), t(60), t(65)], [None, Some("1 min".into()), Some("1 h".into()), Some("1 h 5 min".into())]);
        let named = |by: &str| short(&Mic { by: by.into(), ..mic(None, true) });
        assert_eq!([named("Realtek(R) Audio"), named("Sam\u{2019}s AirPods Pro - Find My Hands-Free"), named("")], ["Realtek", "Sam\u{2019}s AirPods Pro", "Microphone"]);
    }
}
