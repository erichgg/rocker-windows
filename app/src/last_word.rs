//! What he did last to the window, closing it or asking for it. That goes by when he did each, and not by when a busy window got to
//! it: one that wakes reads what was posted before his clicks and keys, whichever came first.
//!
//! Decision (29 December 2026): nothing that Rocker or Windows sends on because of a close counts as another one. Its time is when
//! the window woke, which is after anything he did meanwhile, and his press on the icon was lost to that.

use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_F4;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// When he did something, in Windows' own milliseconds. They start again from zero after 49.7 days, so only a difference says
/// anything. A tick is up to 16 of them, and then the place in the line decides, where both have one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct When {
    pub at: i32,
    /// None for a click or a key, which isn't in the same line as what's posted, and for what's sent straight in. Nothing says which
    /// of those came first in one tick.
    pub place: Option<u32>,
}

impl When {
    pub fn after(self, other: When) -> bool {
        match self.at.wrapping_sub(other.at) {
            0 => self.place.zip(other.place).is_some_and(|(a, b)| a > b),
            later => later > 0,
        }
    }
}

/// One message still waiting for the window, as Windows hands it over.
#[derive(Clone, Copy)]
pub struct Waiting {
    pub message: u32,
    pub w: usize,
    pub l: isize,
    pub when: When,
}

impl Waiting {
    /// For what isn't in the line: the first and the last moment it can have been. Windows doesn't say when another program sent
    /// something, and then `l` is how long before `when` that can be.
    fn between(&self) -> (i32, i32) {
        (self.when.at.wrapping_sub(self.l as i32), self.when.at)
    }
}

/// What Rocker's own messages are called now.
#[derive(Clone, Copy)]
pub struct Ours {
    /// He asked for the window. The number is in `l`, and `w` is from [`request`].
    pub ask: u32,
    /// He closed it with the X or Alt+F4. When he did is in `l`.
    pub shut: u32,
}

/// In the first number of a WM_CLOSE that says in the second when he did what led to it. Windows gives them no meaning.
pub const SAYS_WHEN: usize = 0x5768_656E;

/// What a request says in its first number: the page, and above it when he asked. Whoever asks can wait a while and ask the next
/// window too, and that's still the same request.
pub fn request(page: i32, at: i32) -> usize {
    let at = if matches!(at, 0 | -1) { 1 } else { at }; // those two mean that it doesn't say
    (at as u32 as usize) << 32 | page as u32 as usize
}

/// The page, and when he asked. None when it doesn't say: no other part of Windows sends this, but an older Rocker only sent the page.
pub fn requested(w: usize) -> (i32, Option<i32>) {
    (w as i32, Some((w >> 32) as i32).filter(|at| !matches!(at, 0 | -1)))
}

/// When he asked, by a request's own account if it says, and its place in the line.
fn asked_for(m: &Waiting) -> When {
    When { at: requested(m.w).1.unwrap_or(m.when.at), ..m.when }
}

/// Whether this page, with when he asked for it, goes in place of the last one. The older of two can get here second,
/// when both waited for a window that was closing. A request never waits for anywhere near an hour, and a window can be open for
/// longer than Windows' milliseconds can tell before from after.
///
/// The same request again changes nothing: he has had that page, and he may have gone to another one by himself since.
pub fn newest_page(last: Option<(i32, i32)>, (page, at): (i32, i32)) -> bool {
    last.is_none_or(|last| last != (page, at) && !(1..3_600_000).contains(&last.1.wrapping_sub(at)))
}

/// Alt+F4 as he presses it, and not the key repeating or F4 without Alt, which comes this way too when the window doesn't have the
/// keyboard, as when it's minimised.
pub fn alt_f4(w: usize, l: isize) -> bool {
    w == VK_F4 as usize && l & 1 << 29 != 0 && l & 1 << 30 == 0
}

/// One of the three buttons in the title bar.
pub fn is_button(hit: usize) -> bool {
    matches!(hit as u32, HTMINBUTTON | HTMAXBUTTON | HTCLOSE)
}

/// What a message does to the button that's down in the title bar, or 0 when none is: what's down after it, and the button he
/// clicked with it. A click goes down and up on the same one. Any other press or release, anywhere in the window, ends the one before.
pub fn press(down: u32, message: u32, w: usize) -> (u32, Option<u32>) {
    match message {
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if is_button(w) => (w as u32, None),
        WM_NCLBUTTONUP => (0, (down != 0 && down == w as u32).then_some(down)),
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP | WM_CANCELMODE | WM_CAPTURECHANGED => (0, None),
        _ => (down, None),
    }
}

/// Whether one moment is before another, or in the same tick.
fn up_to(a: i32, b: i32) -> bool {
    b.wrapping_sub(a) >= 0
}

/// Whether a file box keeps the window off at this moment. `changes` is each WM_ENABLE, and `on` is how it is when there's none.
/// Where it can't be told, it's off, so no close is made up.
fn off(at: i32, changes: &[Waiting], on: bool) -> bool {
    let mut on = changes.first().map_or(on, |first| first.w == 0);
    for c in changes {
        let (from, to) = c.between();
        if !up_to(at, to) {
            on = c.w != 0;
        } else if up_to(from, at) {
            on &= c.w != 0;
        }
    }
    !on
}

/// When he closed it last, and which requests come before one of the closes, so he's done with them. `closed` is every close that
/// got through, `button` the one that's down on the title bar, and `on` whether it isn't kept off by a file box, when it only obeys
/// WM_CLOSE. `waiting` is in the order it came out of the line. What ends a press, and what turns the window on and off, isn't in
/// that line, so those can be anywhere in it and go by their time.
///
/// Decision (29 December 2026): each request is held against every close, and not only the last. Two of them can have the same time,
/// and then only one may have a place in the line that says it came after the request.
pub fn settle(mut closed: Vec<When>, asked: &[(isize, When)], mut button: u32, on: bool, waiting: &[Waiting], ours: Ours) -> (i32, Vec<isize>) {
    let mut asked = asked.to_vec();
    let boxes: Vec<Waiting> = waiting.iter().filter(|m| m.message == WM_ENABLE).copied().collect();
    let ends: Vec<Waiting> = waiting.iter().filter(|m| matches!(m.message, WM_CANCELMODE | WM_CAPTURECHANGED)).copied().collect();
    let on = |at| !off(at, &boxes, on);
    // When the button went down, or none when that was before any of this.
    let mut since = None;
    for m in waiting.iter().filter(|m| !matches!(m.message, WM_CANCELMODE | WM_CAPTURECHANGED | WM_ENABLE)) {
        let at = m.when.at;
        let (now, clicked) = press(button, m.message, m.w);
        button = now;
        let said = When { at: m.l as i32, place: None };
        closed.extend(match m.message {
            n if n == ours.ask => {
                if m.l != 0 { asked.push((m.l, asked_for(m))); }
                None
            }
            n if n == ours.shut => Some(said).filter(|_| on(said.at)),
            WM_CLOSE if m.w == SAYS_WHEN => Some(said),
            WM_CLOSE => Some(m.when),
            WM_SYSCOMMAND if m.w as u32 & 0xFFF0 == SC_CLOSE => Some(m.when).filter(|_| on(at)),
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                since = Some(at);
                if !on(at) { button = 0; }
                None
            }
            WM_NCLBUTTONUP if clicked == Some(HTCLOSE) => {
                let ended = ends.iter().map(|c| c.between()).any(|(from, to)| up_to(from, at) && since.is_none_or(|since| up_to(since, to)));
                Some(m.when).filter(|_| on(at) && !ended)
            }
            WM_SYSKEYDOWN if alt_f4(m.w, m.l) => Some(m.when).filter(|_| on(at)),
            _ => None,
        });
    }
    let done = asked.iter().filter(|(_, at)| closed.iter().any(|c| c.after(*at))).map(|(number, _)| *number).collect();
    let last = closed.iter().map(|c| c.at).reduce(|a, b| if b.wrapping_sub(a) > 0 { b } else { a });
    (last.unwrap_or_default(), done)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: Ours = Ours { ask: 0xC001, shut: 0xC002 };

    fn moment(word: &str) -> i32 {
        word.parse::<u32>().unwrap() as i32
    }

    /// "x-sent:100@5000" as its kind, when he did what led to it, and when it came.
    fn parts(word: &str) -> (&str, Option<i32>, i32) {
        let (kind, at) = word.split_once('@').unwrap();
        let (kind, from) = kind.split_once(':').map_or((kind, None), |(kind, from)| (kind, Some(moment(from))));
        (kind, from, moment(at))
    }

    fn message(word: &str, on: i32) -> Waiting {
        let (kind, from, at) = parts(word);
        let long = from.map_or(0, |from| at.wrapping_sub(from) as isize);
        let asked = from.map(|from| from.wrapping_add(on));
        let from = asked.unwrap_or(0) as isize;
        let (message, w, l) = match kind {
            "down" => (WM_NCLBUTTONDOWN, HTCLOSE as usize, 0),
            "up" => (WM_NCLBUTTONUP, HTCLOSE as usize, 0),
            "up-off" => (WM_NCLBUTTONUP, HTCAPTION as usize, 0),
            "down-min" => (WM_NCLBUTTONDOWN, HTMINBUTTON as usize, 0),
            "down-title" => (WM_NCLBUTTONDOWN, HTCAPTION as usize, 0),
            "down-client" => (WM_LBUTTONDOWN, 1, 0),
            "up-client" => (WM_LBUTTONUP, 0, 0),
            "cancel" => (WM_CANCELMODE, 0, long),
            "capture-lost" => (WM_CAPTURECHANGED, 0, long),
            "box" => (WM_ENABLE, 0, long),
            "box-gone" => (WM_ENABLE, 1, long),
            "minimise" => (WM_SYSCOMMAND, SC_MINIMIZE as usize, 0),
            "f4" => (WM_SYSKEYDOWN, VK_F4 as usize, 0x203E_0001),
            "held-f4" => (WM_SYSKEYDOWN, VK_F4 as usize, 0x603E_0001),
            "bare-f4" => (WM_SYSKEYDOWN, VK_F4 as usize, 0x003E_0001),
            "taskbar" => (WM_SYSCOMMAND, SC_CLOSE as usize, 0),
            "close" | "sent" => (WM_CLOSE, 0, 0),
            "off" => (WM_CLOSE, SAYS_WHEN, from),
            "shut" => (OURS.shut, 0, from),
            // One that says when he asked comes later than that. The others are as an older Rocker sent them.
            ask => (OURS.ask, asked.map_or(2, |at| request(2, at)), ask.strip_prefix("ask").unwrap_or_else(|| panic!("{word}")).parse().unwrap()),
        };
        Waiting { message, w, l, when: When { at: at.wrapping_add(on), place: None } }
    }

    fn his(m: &Waiting) -> bool {
        matches!(m.message, WM_NCLBUTTONDOWN | WM_NCLBUTTONUP | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_SYSKEYDOWN | WM_CANCELMODE | WM_CAPTURECHANGED | WM_ENABLE)
    }

    /// What's posted comes out of the line in order. His clicks and keys come after all of that, from Windows' other one.
    fn placed(words: &[&str], on: i32, from: usize) -> Vec<Waiting> {
        let mut all: Vec<Waiting> = words.iter().map(|word| message(word, on)).collect();
        for (i, m) in all.iter_mut().enumerate() {
            m.when.place = (!his(m) && !words[i].starts_with("sent@")).then_some((from + i) as u32);
        }
        all.sort_by_key(his);
        all
    }

    /// Ways to get this wrong, each as what it would make of the closes that got through and the messages that wait.
    /// ROCKER_WRONG_CURE=NAME runs the test with one of them, and then it has to fail.
    const WRONG: [(&str, Cure); 9] = [
        ("wake-time", |_, all| for m in all { if m.message == OURS.shut { m.l = m.when.at as isize } }),
        ("each-tray-close", |_, all| for m in all { if m.message == WM_CLOSE { m.w = 0 } }),
        ("held-key", |_, all| for m in all { if m.message == WM_SYSKEYDOWN { m.l &= !(1 << 30) } }),
        ("not-looked-at", |_, all| all.clear()),
        ("by-kind", |_, all| {
            all.sort_by_key(|m| (m.message != OURS.ask, m.message));
            for m in all { m.when.place = m.when.place.map(|_| u32::MAX); }
        }),
        ("last-close-only", |closed, _| *closed = closed.iter().copied().reduce(|a, b| if b.at.wrapping_sub(a.at) > 0 { b } else { a }).into_iter().collect()),
        ("old-press", |_, all| all.retain(|m| !his(m) || matches!(m.message, WM_SYSKEYDOWN | WM_CANCELMODE | WM_CAPTURECHANGED | WM_ENABLE) || is_button(m.w))),
        ("ended-press", |_, all| all.retain(|m| !matches!(m.message, WM_CANCELMODE | WM_CAPTURECHANGED))),
        ("one-flag", |_, all| all.retain(|m| m.message != WM_ENABLE)),
    ];
    type Cure = fn(&mut Vec<When>, &mut Vec<Waiting>);

    #[test]
    fn what_he_did_last_is_what_counts() {
        let cure = std::env::var("ROCKER_WRONG_CURE").ok().map(|name| WRONG.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("no wrong cure is called {name}")).1);
        let (orders, wrong) = tried(cure.unwrap_or(|_, _| ()));
        println!("{orders} orders, {} wrong", wrong.len());
        assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
    }

    #[test]
    fn each_wrong_cure_is_caught() {
        for (name, cure) in WRONG {
            let (_, wrong) = tried(cure);
            println!("{name}: {} wrong", wrong.len());
            assert!(!wrong.is_empty(), "{name}");
        }
    }

    /// Every order in the file, and each again with Windows' clock starting from zero at and between any two moments in it. How many
    /// orders there are, and what came out wrong.
    fn tried(cure: Cure) -> (usize, Vec<String>) {
        let lines: Vec<&str> = include_str!("last_word.txt").lines().filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
        let orders = lines.len();
        let mut wrong = Vec::new();
        for line in lines {
            let [name, order, when, done] = line.split(';').map(str::trim).collect::<Vec<_>>()[..] else { panic!("{line}") };
            let (first, rest) = order.split_once(" | ").unwrap();
            let words: Vec<&str> = first.split(' ').chain(rest.split(' ')).filter(|w| w.contains('@')).collect();
            let mut moves: Vec<i32> = words.iter().flat_map(|w| { let (_, from, at) = parts(w); [Some(at), from] }).flatten().flat_map(|at| [0i32, -1, i32::MIN, i32::MAX].map(|turn| turn.wrapping_sub(at))).collect();
            moves.push(0);
            for on in moves {
                // What the window has read: the requests, and the closes that got through.
                let (mut asked, mut closed, mut button) = (Vec::new(), Vec::new(), 0);
                let read: Vec<&str> = first.split(' ').collect();
                for m in placed(&read, on, 0) {
                    button = press(button, m.message, m.w).0;
                    match m.message {
                        n if n == OURS.ask => asked.push((m.l, asked_for(&m))),
                        n if n == OURS.shut => closed.push(When { at: m.l as i32, place: None }),
                        WM_CLOSE if m.w == SAYS_WHEN => closed.push(When { at: m.l as i32, place: None }),
                        WM_CLOSE | WM_SYSCOMMAND => closed.push(m.when),
                        _ => {}
                    }
                }
                let still: Vec<&str> = rest.split(' ').filter(|w| w.contains('@')).collect();
                let mut waiting = placed(&still, on, read.len());
                // How it is in the end.
                let on_or_off = waiting.iter().rev().find(|m| m.message == WM_ENABLE).map_or(!rest.starts_with("off-now"), |m| m.w != 0);
                cure(&mut closed, &mut waiting);
                let (got, heard) = settle(closed, &asked, button, on_or_off, &waiting, OURS);
                let heard = heard.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(" ");
                if (got, heard.as_str()) != (moment(when).wrapping_add(on), done) {
                    wrong.push(format!("{name}, moved by {on}: closed at {}, and heard [{heard}]", got.wrapping_sub(on)));
                }
            }
        }
        (orders, wrong)
    }

    #[test]
    fn a_click_goes_down_and_up_on_the_same_button() {
        let click = |all: &[(u32, u32)]| {
            let mut down = 0;
            all.iter().filter_map(|&(message, hit)| { let (now, clicked) = press(down, message, hit as usize); down = now; clicked }).collect::<Vec<_>>()
        };
        let (down, up, twice) = (WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCLBUTTONDBLCLK);
        assert_eq!(click(&[(down, HTCLOSE), (up, HTCLOSE)]), [HTCLOSE]);
        assert_eq!(click(&[(down, HTMAXBUTTON), (up, HTMAXBUTTON), (twice, HTMAXBUTTON), (up, HTMAXBUTTON)]), [HTMAXBUTTON; 2]);
        assert_eq!(click(&[(down, HTCLOSE), (WM_NCMOUSEMOVE, HTCAPTION), (WM_NCMOUSELEAVE, 0), (up, HTCLOSE)]), [HTCLOSE], "off it and back on");
        // Whatever ends the press, a stray release does nothing after it.
        for (message, hit) in [(up, HTCAPTION), (up, HTMINBUTTON), (down, HTCAPTION), (down, HTMINBUTTON), (twice, HTCAPTION), (WM_LBUTTONDOWN, 1), (WM_LBUTTONUP, 0), (WM_CANCELMODE, 0), (WM_CAPTURECHANGED, 0)] {
            assert_eq!(click(&[(down, HTCLOSE), (message, hit), (up, HTCLOSE)]), [0; 0], "{message} {hit}");
        }
        assert_eq!(click(&[(up, HTCLOSE)]), [0; 0]);
    }

    #[test]
    fn the_newest_page_wins_whichever_gets_there_first() {
        for (page, at) in [(0, 1), (2, 100), (-2, 5000), (7, i32::MIN), (1, i32::MAX), (3, -2)] {
            assert_eq!(requested(request(page, at)), (page, Some(at)));
        }
        for at in [0, -1] { assert_eq!(requested(request(2, at)), (2, Some(1))); }
        // From an older Rocker: a page, and a number below zero.
        assert_eq!(requested(2), (2, None));
        assert_eq!(requested(-2i32 as usize), (-2, None));
        for on in [0, -150, -100, i32::MAX - 150, i32::MIN] {
            let at = |t: i32| t.wrapping_add(on);
            assert!(newest_page(None, (2, at(100))) && newest_page(Some((0, at(100))), (2, at(200))) && newest_page(Some((0, at(100))), (2, at(100))));
            assert!(!newest_page(Some((0, at(200))), (2, at(100))));
            // The same one again, and the same page asked for once more.
            assert!(!newest_page(Some((2, at(100))), (2, at(100))) && newest_page(Some((2, at(100))), (2, at(200))));
            // The window has been open for weeks.
            assert!(newest_page(Some((0, at(0))), (2, at(i32::MAX))) && newest_page(Some((0, at(0))), (2, at(i32::MAX).wrapping_add(1000))));
        }
    }

    #[test]
    fn only_alt_with_f4_as_it_goes_down_closes() {
        assert!(alt_f4(VK_F4 as usize, 0x203E_0001));
        assert!(!alt_f4(VK_F4 as usize, 0x003E_0001) && !alt_f4(VK_F4 as usize, 0x603E_0001) && !alt_f4(0x72, 0x203D_0001));
    }
}
