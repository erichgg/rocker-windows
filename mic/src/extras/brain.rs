//! What a press does, and what he's told about it. It knows nothing about Windows or the clock, so tests can give it
//! made-up microphones, keys, and times.
//!
//! What he's told always comes from what was read back, never from what was asked for.

use std::time::{Duration, Instant};

use super::sounds::Sound;
use crate::screens::words::{Tone, muted, muted_head};
use crate::{Hears, Now, State};

/// A mute is read back in a few thousandths of a second. This long without it, and he's told it may not have worked.
const LATE: Duration = Duration::from_millis(700);
/// How long the microphone stays open after the talk key is let go, so the end of the last word isn't cut off.
pub const TAIL: Duration = Duration::from_millis(200);

/// What shows for a moment.
#[derive(Debug, Clone, PartialEq)]
pub struct Sign {
    pub tone: Tone,
    /// The microphone is drawn crossed out.
    pub muted: bool,
    /// He may be heard when he thinks he isn't, or something changed that he didn't ask for. It stays longer, and shows
    /// even when the signs are off.
    pub alarm: bool,
    pub head: String,
    /// The second line, in three parts, because the keys are drawn in orange: "Discord is listening.", "Ctrl+Alt+M", "unmutes".
    pub sub: String,
    pub keys: String,
    pub does: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    MuteAll(bool),
    Sign(Sign),
    Sound(Sound),
}

/// Push to talk, while it's on.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Talk {
    /// Muted, and the key opens it.
    Ready,
    Held,
    /// Let go, and closing at this moment.
    Closing(Instant),
    /// He pressed the shortcut, so the key does nothing until he presses it again.
    Shut,
}

#[derive(Debug, Default)]
pub struct Brain {
    /// "Ctrl+Alt+M". Empty while the shortcut isn't ours.
    pub keys: String,
    /// "Mouse back".
    pub talk_key: String,
    talk: Option<Talk>,
    now: Now,
    /// What he last asked for with the shortcut, and when. Gone once it's been read back.
    asked: Option<(bool, Instant)>,
}

impl Brain {
    pub fn talking(&self) -> bool {
        self.talk.is_some()
    }

    /// The talk key matters now, so it has to be looked at.
    pub fn watches_key(&self) -> bool {
        self.talk.is_some_and(|t| t != Talk::Shut)
    }

    /// When `tick` has something to do next.
    pub fn next(&self) -> Option<Instant> {
        let closing = if let Some(Talk::Closing(at)) = self.talk { Some(at) } else { None };
        [self.asked.map(|(_, at)| at + LATE), closing].into_iter().flatten().min()
    }

    fn sign(&self, tone: Tone, head: &str, sub: impl Into<String>) -> Do {
        Do::Sign(Sign { tone, muted: tone == Tone::Muted, alarm: false, head: head.into(), sub: sub.into(), keys: String::new(), does: String::new() })
    }

    /// The same, with what the shortcut would do. While there's no shortcut, that's left out.
    fn sign_and_keys(&self, tone: Tone, head: &str, sub: impl Into<String>, does: &str) -> Do {
        let (keys, does) = if self.keys.is_empty() { Default::default() } else { (self.keys.clone(), does.to_string()) };
        Do::Sign(Sign { tone, muted: tone == Tone::Muted, alarm: false, head: head.into(), sub: sub.into(), keys, does })
    }

    /// The shortcut.
    pub fn pressed(&mut self, at: Instant) -> Vec<Do> {
        if let Some(talk) = self.talk {
            let shut = talk != Talk::Shut;
            self.talk = Some(if shut { Talk::Shut } else { Talk::Ready });
            if shut {
                // He's told once it's been read back, or that it didn't work. It can be so already.
                self.asked = Some((true, at));
                let mut all = vec![Do::MuteAll(true)];
                all.extend(self.answer());
                return all;
            }
            let ready = Sign { tone: Tone::Muted, muted: true, alarm: false, head: "Push to talk is on".into(), sub: "Hold".into(), keys: self.talk_key.clone(), does: "to talk".into() };
            return vec![Do::MuteAll(true), Do::Sign(ready), Do::Sound(Sound::On)];
        }
        // A second press before the first was read back turns that one round.
        let mute = match self.asked {
            Some((asked, _)) => !asked,
            None => !muted(&self.now),
        };
        self.asked = Some((mute, at));
        vec![Do::MuteAll(mute)]
    }

    /// Turn push to talk on or off. Either way it's muted after: a setting never opens a microphone.
    pub fn set_talk(&mut self, on: bool) -> Vec<Do> {
        if on == self.talk.is_some() {
            return vec![];
        }
        self.asked = None;
        self.talk = on.then_some(Talk::Ready);
        vec![Do::MuteAll(true)]
    }

    /// The talk key went down or came up.
    pub fn key(&mut self, down: bool, at: Instant) -> Vec<Do> {
        match (self.talk, down) {
            (Some(Talk::Ready), true) => {
                self.talk = Some(Talk::Held);
                vec![Do::MuteAll(false)]
            }
            // It hadn't closed yet.
            (Some(Talk::Closing(_)), true) => {
                self.talk = Some(Talk::Held);
                vec![]
            }
            (Some(Talk::Held), false) => {
                self.talk = Some(Talk::Closing(at + TAIL));
                vec![]
            }
            _ => vec![],
        }
    }

    /// Before the program ends. A key that's held mustn't leave it open for good.
    pub fn end(&mut self) -> Vec<Do> {
        let open = matches!(self.talk, Some(Talk::Held | Talk::Closing(_)));
        self.talk = self.talk.map(|_| Talk::Shut);
        if open { vec![Do::MuteAll(true)] } else { vec![] }
    }

    pub fn tick(&mut self, at: Instant) -> Vec<Do> {
        let mut all = vec![];
        if let Some(Talk::Closing(when)) = self.talk
            && at >= when
        {
            self.talk = Some(Talk::Ready);
            // Asked for like the shortcut, so a microphone that won't close is said out loud.
            self.asked = Some((true, at));
            all.push(Do::MuteAll(true));
        }
        if let Some((mute, since)) = self.asked
            && at >= since + LATE
        {
            self.asked = None;
            if muted(&self.now) != mute {
                all.extend(self.failed(mute));
            }
        }
        all
    }

    fn alarm(sign: Do) -> [Do; 2] {
        let sign = if let Do::Sign(s) = sign { Do::Sign(Sign { alarm: true, ..s }) } else { sign };
        [sign, Do::Sound(Sound::Wrong)]
    }

    fn failed(&self, mute: bool) -> [Do; 2] {
        let why = self.now.wrong.clone();
        let sign = if mute {
            self.sign(Tone::Bad, "Your mic may still be on", why.unwrap_or_else(|| "Muting didn't work".into()))
        } else {
            self.sign_and_keys(Tone::Bad, "Your mic didn't unmute", why.unwrap_or_default(), "tries again")
        };
        Self::alarm(sign)
    }

    /// What he asked for is so, so he's told.
    fn answer(&mut self) -> Vec<Do> {
        let after = muted(&self.now);
        if self.asked.is_none_or(|(mute, _)| mute != after) {
            return vec![];
        }
        self.asked = None;
        self.say(after)
    }

    fn say(&self, muted: bool) -> Vec<Do> {
        let now = &self.now;
        if muted {
            let head = muted_head(now);
            let sign = if now.mics.is_empty() {
                self.sign(Tone::Muted, head, "The next one starts muted")
            } else if self.talk == Some(Talk::Shut) {
                self.sign_and_keys(Tone::Muted, head, format!("{} is off too.", self.talk_key), "turns it back on")
            } else {
                self.sign_and_keys(Tone::Muted, head, "", "unmutes")
            };
            return vec![sign, Do::Sound(Sound::Muted)];
        }
        let hear: Vec<&str> = now.apps.iter().filter(|a| now.hears(a) == Hears::Yes).map(|a| a.name.as_str()).collect();
        let (tone, sub) = match hear[..] {
            _ if now.mics.is_empty() => (Tone::Good, "No mic plugged in. The next one starts on".to_string()),
            [] if now.apps.iter().any(|a| now.hears(a) == Hears::DiscordUnknown) => {
                (Tone::Good, if now.discord_was == Some(true) { "You were muted in Discord" } else { "Open Discord to see if you're muted there" }.into())
            }
            [] if now.apps.iter().any(|a| now.hears(a) == Hears::MutedInDiscord) => (Tone::Good, "You're muted in Discord".into()),
            [] => (Tone::Good, "Nobody's listening".into()),
            [one] => (Tone::Bad, format!("{one} is listening")),
            _ => (Tone::Bad, format!("{} apps are listening", hear.len())),
        };
        vec![self.sign(tone, "Your mic is on", sub), Do::Sound(Sound::On)]
    }

    /// Something changed, and this is how it is now.
    pub fn changed(&mut self, now: &Now) -> Vec<Do> {
        let was = std::mem::replace(&mut self.now, now.clone());
        let (before, after) = (muted(&was), muted(now));
        let undone = |n: &Now| n.mics.iter().filter_map(|m| m.undone).max();
        if now.mute_all && undone(now) > undone(&was) {
            self.asked = None;
            let head = "Something unmuted your mic";
            let sign = if after { self.sign(Tone::Muted, head, "It's muted again now") } else { self.sign_and_keys(Tone::Bad, head, "", "mutes it again") };
            return Self::alarm(sign).into();
        }
        // Push to talk opens and closes all the time. A sound each time is enough, and it's the same two.
        if let Some(talk @ (Talk::Ready | Talk::Held | Talk::Closing(_))) = self.talk {
            if self.asked.is_some_and(|(mute, _)| mute == after) {
                self.asked = None;
            }
            return match (before, after) {
                // The panel's button opened it, not the key, so it stays open. That has to be seen.
                (true, false) if talk == Talk::Ready => self.say(false),
                (true, false) => vec![Do::Sound(Sound::On)],
                (false, true) => vec![Do::Sound(Sound::Muted)],
                _ => vec![],
            };
        }
        if self.asked.is_some() {
            return self.answer();
        }
        if before != after {
            // Nobody asked here, so it was the panel's button, a headset's own button, or Windows' settings.
            let all = self.say(after);
            // He's looking at the panel, or it's only the first look at how things are.
            return if was.mute_all != now.mute_all || was == Now::default() { vec![] } else { all };
        }
        // He's talking to an app that can't hear him, most likely T3 Code.
        let new = now.apps.iter().find(|a| after && !a.discord() && a.state == State::Listening && !was.apps.iter().any(|w| w.key == a.key && w.state == State::Listening));
        match new {
            Some(app) if was != Now::default() => vec![self.sign_and_keys(Tone::Muted, "Your mic is muted", format!("{} is listening.", app.name), "unmutes")],
            _ => vec![],
        }
    }
}

#[cfg(test)]
mod tests;
