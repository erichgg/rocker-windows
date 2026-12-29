//! Whether he's muted in Discord. Windows only sees that Discord has the microphone open, and that looks the same either
//! way, so this reads the one thing that knows: Discord's own Mute button, the way a screen reader does.
//!
//! It only looks while Discord has a microphone running. It reads the state of Mute and Deafen and nothing else on the
//! page, never clicks, and never goes online.
//!
//! Discord's page is drawn by Chromium, which can stop updating what a screen reader sees while the window is minimized or
//! fully covered. The button then keeps its old answer. Measured with Edge on 28 December 2026: Chromium takes the page's
//! own small window away for exactly that long, so an answer only counts while that one is there.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationCondition, IUIAutomationElement, TreeScope_Descendants,
    UIA_IsTogglePatternAvailablePropertyId, UIA_NamePropertyId, UIA_ToggleToggleStatePropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, EnumWindows, GWL_STYLE, GetClassNameW, GetWindowLongW, GetWindowThreadProcessId, IsWindowVisible, WS_VISIBLE};
use windows::core::{BOOL, Interface, Result};

use crate::{Msg, Now};

/// Asking one known button takes about a millisecond. Finding it takes about fifty, in Discord's own time.
const EVERY: Duration = Duration::from_millis(400);
const AGAIN: Duration = Duration::from_secs(3);
/// How often it says the same again, and how long an answer counts without that.
const STILL: Duration = Duration::from_secs(2);
pub(crate) const STALE: Duration = Duration::from_secs(6);
/// Discord can hang, and then it's this long until it's called unknown.
const PATIENCE: u32 = 2000;

/// The desktop app itself. A browser tab or a different program named Discord isn't enough.
pub(crate) fn is_discord(program: &str) -> bool {
    ["Discord.exe", "DiscordPTB.exe", "DiscordCanary.exe"].iter().any(|name| file(program).eq_ignore_ascii_case(name))
}

fn file(program: &str) -> &str {
    program.rsplit(['/', '\\']).next().unwrap_or_default()
}

/// What the button last said, and how far that can be trusted.
#[derive(Default)]
pub(crate) struct Heard {
    says: Option<bool>,
    at: Option<Instant>,
    /// The last sure answer since this Discord started listening.
    was: Option<bool>,
    of: Option<String>,
}

impl Heard {
    pub fn hear(&mut self, says: Option<bool>, at: Instant) {
        (self.says, self.at) = (says, Some(at));
    }

    /// The reader says the same again every few seconds. Without that an answer is old, and an old "muted" could be wrong.
    pub fn says(&mut self, at: Instant) -> Option<bool> {
        if self.at.is_none_or(|heard| at.duration_since(heard) >= STALE) {
            self.says = None;
        }
        self.says
    }

    /// What it said in an earlier call, or in another Discord, says nothing about this one.
    pub fn put(&mut self, now: &mut Now, at: Instant) {
        let of = now.discord_listening().map(|a| a.key.clone());
        if of != self.of || of.is_none() {
            *self = Heard { of, ..Default::default() };
        }
        self.was = self.says(at).or(self.was);
        (now.discord, now.discord_was) = (self.says, self.was);
    }
}

/// Passes every change on, and has the button watched for as long as Discord has a microphone running. The thread ends
/// with the closure.
pub(crate) fn watched(tell: Sender<Msg>, mut changed: impl FnMut(Now) + Send + 'static) -> impl FnMut(Now) + Send + 'static {
    let (want, wanted) = channel();
    let _ = std::thread::Builder::new().name("discord mute".into()).spawn(move || crate::device::with_com(|| watch(wanted, tell)));
    let mut was = None;
    move |now: Now| {
        let is = now.discord_listening().map(|a| file(a.program.as_deref().unwrap_or(&a.key)).to_ascii_lowercase());
        if is != was {
            was = is.clone();
            let _ = want.send(is);
        }
        changed(now)
    }
}

/// `wanted` is the file name of the Discord that's listening.
fn watch(wanted: Receiver<Option<String>>, tell: Sender<Msg>) {
    let mut last = None;
    let mut said = Instant::now();
    // Asleep until Discord has the microphone.
    while let Ok(on) = wanted.recv() {
        let Some(mut on) = on else { continue };
        // Made anew each time, so nothing of Discord's is held while it isn't listening.
        let mut reader = None;
        let mut found = None;
        let mut missed = 0;
        loop {
            if reader.is_none() {
                reader = Reader::new().ok();
            }
            let now = reader.as_ref().and_then(|r| r.muted(&on, &mut found));
            missed = if now.is_some() { 0 } else { missed + 1 };
            // Discord makes the button anew now and then, and it's gone for a moment.
            if (now != last && missed != 1) || (now.is_some() && said.elapsed() >= STILL) {
                last = now;
                said = Instant::now();
                if tell.send(Msg::Discord(now)).is_err() {
                    return;
                }
            }
            match wanted.recv_timeout(if found.is_some() || missed < 5 { EVERY } else { AGAIN }) {
                Ok(Some(other)) => (on, found, missed) = (other, None, 0),
                Ok(None) => break,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        if last.take().is_some() && tell.send(Msg::Discord(None)).is_err() {
            return;
        }
    }
}

/// Mute and Deafen, from the corner with his name, and the window they're in.
struct Pair {
    mute: IUIAutomationElement,
    deafen: IUIAutomationElement,
    window: HWND,
    /// The page was being drawn the last time too. Just after it comes back, the button can still have its old answer.
    drawn: bool,
}

struct Reader {
    uia: IUIAutomation,
    switches: IUIAutomationCondition,
    names: IUIAutomationCacheRequest,
}

impl Reader {
    fn new() -> Result<Reader> {
        // SAFETY: COM is on in this thread, and every object is used only here.
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            if let Ok(newer) = uia.cast::<IUIAutomation2>() {
                newer.SetConnectionTimeout(PATIENCE)?;
                newer.SetTransactionTimeout(PATIENCE)?;
            }
            // The call screen has a second Mute button that doesn't say whether it's on. Only one that does counts.
            let switches = uia.CreatePropertyCondition(UIA_IsTogglePatternAvailablePropertyId, &VARIANT::from(true))?;
            let names = uia.CreateCacheRequest()?;
            names.AddProperty(UIA_NamePropertyId)?;
            Ok(Reader { uia, switches, names })
        }
    }

    /// None when Discord's window is closed or out of sight, when it isn't in English, or when it doesn't answer.
    fn muted(&self, program: &str, found: &mut Option<Pair>) -> Option<bool> {
        if found.as_ref().and_then(Pair::muted).is_none() {
            *found = windows(program).into_iter().find_map(|window| self.find(window).ok().flatten());
        }
        let pair = found.as_mut()?;
        let was = std::mem::replace(&mut pair.drawn, drawn(pair.window));
        // Drawn on both sides of the reading, so it can't have stopped in between.
        pair.muted().filter(|_| was && pair.drawn && drawn(pair.window))
    }

    fn find(&self, window: HWND) -> Result<Option<Pair>> {
        // SAFETY: as above. A window that has gone is an error, and not a crash.
        unsafe {
            let all = self.uia.ElementFromHandle(window)?.FindAllBuildCache(TreeScope_Descendants, &self.switches, &self.names)?;
            let mut named = vec![];
            for n in 0..all.Length()? {
                let one = all.GetElement(n)?;
                if let Some(which) = which(&one.CachedName()?.to_string()) {
                    named.push((which, one));
                }
            }
            Ok(pair(named).map(|(mute, deafen)| Pair { mute, deafen, window, drawn: false }))
        }
    }
}

impl Pair {
    /// Deafened is muted too.
    fn muted(&self) -> Option<bool> {
        let on = |button: &IUIAutomationElement| {
            // SAFETY: as above. A button that has gone is an error.
            let state = unsafe { button.GetCurrentPropertyValue(UIA_ToggleToggleStatePropertyId) }.ok()?;
            match i32::try_from(&state).ok()? {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            }
        };
        Some(on(&self.mute)? | on(&self.deafen)?)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Which {
    Mute,
    Deafen,
}

fn which(name: &str) -> Option<Which> {
    // Some versions put the keys after it: "Mute (Ctrl+Shift+M)".
    match name.split('(').next().unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "mute" | "unmute" => Some(Which::Mute),
        "deafen" | "undeafen" => Some(Which::Deafen),
        _ => None,
    }
}

/// One of each, or nothing. With two that both claim to be Mute, either could be the wrong one.
fn pair<T>(named: Vec<(Which, T)>) -> Option<(T, T)> {
    let (mut mute, mut deafen) = (None, None);
    for (which, one) in named {
        let place = if which == Which::Mute { &mut mute } else { &mut deafen };
        if place.replace(one).is_some() {
            return None;
        }
    }
    mute.zip(deafen)
}

/// Whether Chromium is drawing the page in this window, and so keeping its buttons' answers up to date.
fn drawn(window: HWND) -> bool {
    unsafe extern "system" fn each(child: HWND, seen: LPARAM) -> BOOL {
        // SAFETY: `seen` is the bool below, which outlives the call. The rest only reads.
        unsafe {
            let mut class = [0u16; 32];
            let length = GetClassNameW(child, &mut class) as usize;
            if String::from_utf16_lossy(&class[..length]) == "Chrome_RenderWidgetHostHWND" && GetWindowLongW(child, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0 {
                *(seen.0 as *mut bool) = true;
            }
        }
        true.into()
    }
    let mut seen = false;
    // SAFETY: `each` runs only during this call.
    let _ = unsafe { EnumChildWindows(Some(window), Some(each), LPARAM(&raw mut seen as isize)) };
    seen
}

/// This Discord's own windows that are open. The main one and its small ones look alike from outside.
fn windows(program: &str) -> Vec<HWND> {
    struct Seen<'a>(&'a str, Vec<HWND>);
    unsafe extern "system" fn each(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the one below, which outlives the call. The rest only reads.
        unsafe {
            let mut class = [0u16; 32];
            let length = GetClassNameW(window, &mut class) as usize;
            let seen = &mut *(list.0 as *mut Seen);
            if IsWindowVisible(window).as_bool() && String::from_utf16_lossy(&class[..length]) == "Chrome_WidgetWin_1" {
                let mut id = 0;
                GetWindowThreadProcessId(window, Some(&mut id));
                if desk_tools::program::path_of(id).is_some_and(|path| file(&path).eq_ignore_ascii_case(seen.0)) {
                    seen.1.push(window);
                }
            }
        }
        true.into()
    }
    let mut list = Seen(program, vec![]);
    // SAFETY: `each` runs only during this call.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut list as isize)) };
    list.1
}

/// What it reads right now, for a check by hand.
#[doc(hidden)]
pub fn read_once() -> std::result::Result<Option<bool>, String> {
    let mut answer = Err("Windows' reader didn't start".to_string());
    crate::device::with_com(|| {
        answer = Reader::new().map_err(|e| e.message()).map(|r| {
            // The first look finds it, and the second is the one that counts.
            let mut found = None;
            let _ = r.muted("discord.exe", &mut found);
            std::thread::sleep(EVERY);
            r.muted("discord.exe", &mut found)
        });
    });
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, State};

    #[test]
    fn an_old_muted_never_outlives_its_reading_its_call_or_its_discord() {
        let app = |key: &str| App { name: "Discord".into(), key: key.into(), program: None, state: State::Listening, since: None, on: vec![], shared: false };
        let one = || Now { apps: vec![app("Discord.exe")], ..Default::default() };
        let start = Instant::now();
        let after = |secs| start + Duration::from_secs(secs);
        let mut heard = Heard::default();
        let look = |heard: &mut Heard, mut now: Now, at| {
            heard.put(&mut now, at);
            (now.discord, now.discord_was)
        };
        assert_eq!(look(&mut heard, one(), start), (None, None));
        heard.hear(Some(true), start);
        assert_eq!(look(&mut heard, one(), after(1)), (Some(true), Some(true)));
        // The reader hung.
        assert_eq!(look(&mut heard, one(), after(7)), (None, Some(true)));
        heard.hear(Some(false), after(8));
        assert_eq!(look(&mut heard, one(), after(8)), (Some(false), Some(false)));
        // Its window went out of sight.
        heard.hear(None, after(9));
        assert_eq!(look(&mut heard, one(), after(9)), (None, Some(false)));
        // The call ended, and a late answer from it came in.
        heard.hear(Some(true), after(10));
        assert_eq!(look(&mut heard, Now::default(), after(10)), (None, None));
        assert_eq!(look(&mut heard, one(), after(10)), (None, None));
        // Another Discord took over, and then both listen.
        heard.hear(Some(true), after(11));
        assert_eq!(look(&mut heard, Now { apps: vec![app("DiscordPTB.exe")], ..Default::default() }, after(11)), (None, None));
        heard.hear(Some(true), after(12));
        assert_eq!(look(&mut heard, Now { apps: vec![app("Discord.exe"), app("DiscordPTB.exe")], ..Default::default() }, after(12)), (None, None));
    }

    #[test]
    fn only_discords_own_buttons_count_and_two_of_one_kind_say_nothing() {
        assert_eq!([which("Mute"), which(" Unmute (Ctrl+Shift+M)"), which("Undeafen")], [Some(Which::Mute), Some(Which::Mute), Some(Which::Deafen)]);
        assert_eq!([which("Mute #general"), which("Turn On Camera"), which(""), which("Mute server")], [None; 4]);
        assert_eq!(pair(vec![(Which::Mute, 1), (Which::Deafen, 2)]), Some((1, 2)));
        assert_eq!(pair(vec![(Which::Mute, 1), (Which::Deafen, 2), (Which::Mute, 3)]), None);
        assert_eq!(pair(vec![(Which::Mute, 1)]), None);
        assert!(is_discord(r"C:\Apps\discord.exe") && !is_discord(r"C:\Apps\NotDiscord.exe"));
    }
}
