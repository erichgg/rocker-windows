//! When the dock is out, away, or gone, as DOCK.md section 5 says. Plain facts in, plain orders out, so every case is
//! tested without a window.
//!
//! - Nothing covers the screen: the dock is out.
//! - A maximized window, or one snapped under a piece: the dock is away, and a clear window one pixel high lies along
//!   the bottom edge. Windows tells us when the pointer reaches it. Nothing runs until then.
//! - The pointer rests on that row for 300 ms: the dock comes up over the window. It goes 400 ms after the pointer
//!   leaves it, or at once when another window comes to the front.
//! - A full-screen app: the dock is gone, with no edge, no clock, and no timer of any kind.
//!
//! Every timer here is one wait, started by something he did, and none repeats.

use crate::cover::Cover;

/// How long the pointer rests on the bottom row before the dock comes.
pub const REST_MS: u32 = 300;
/// How long after the pointer leaves the dock it goes again.
pub const LEAVE_MS: u32 = 400;
/// How long the edge steps aside after a press landed on it, so the next press reaches the app under it.
pub const ASIDE_MS: u32 = 2000;
/// The slides, up and down.
pub const UP_MS: u32 = 160;
pub const DOWN_MS: u32 = 120;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    /// Shown, with nothing in its way.
    Out,
    /// Hidden behind a window. Its windows are really gone, and the edge listens.
    Away,
    /// Shown over a window because he asked.
    Up,
    /// A full-screen app has the screen. Nothing of ours exists.
    Gone,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Edge {
    #[default]
    Quiet,
    /// The pointer is on the row and the 300 ms are running.
    Resting,
    /// A button was down or a drag passed. It won't try again until the pointer has left the row.
    Refused,
    /// A press landed on the edge, so its window is gone for two seconds.
    Aside,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wait {
    Rest,
    Leave,
    Aside,
}

/// What happened.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// The windows changed, and this is what has the screen now.
    Cover(Cover),
    /// Rocker's Start opened or closed.
    Start(bool),
    /// The pointer moved on the bottom row. `button` when any mouse button is down.
    EdgeMove { button: bool },
    EdgeLeave,
    EdgePress,
    /// The pointer came onto the dock, one of its cards, or the bottom row, or left them all.
    Over(bool),
    /// Another window came to the front: he pressed in a window, or switched.
    Front,
    /// A wait ended. For `Rest` and `Aside`, `on_row` says if the pointer is on the bottom row now.
    Done(Wait, bool),
}

/// What to do about it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Order {
    /// Make the dock's windows. `slide` when it comes because he asked.
    Show { slide: bool },
    /// Destroy them.
    Hide { slide: bool },
    /// Make or destroy the one-pixel window along the bottom edge.
    Edge(bool),
    /// Start one wait of this many milliseconds, or stop it.
    Start(Wait, u32),
    Stop(Wait),
    /// The once-a-minute clock wake-up, which only runs while the dock can be seen.
    Clock(bool),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Hide {
    cover: Cover,
    /// Start is open, which brings the dock up until Start closes.
    start: bool,
    /// Up over a window because he asked for it at the edge, or was on it when Start closed.
    called: bool,
    /// The pointer is on the dock, a card, or the bottom row.
    over: bool,
    edge: Edge,
    /// The 400 ms after the pointer left are running.
    leaving: bool,
}

/// Everything that follows from the state, so two states can be compared and only the differences ordered.
#[derive(PartialEq, Eq)]
struct Shape {
    shown: bool,
    edge: bool,
    rest: bool,
    leave: bool,
    aside: bool,
}

impl Hide {
    pub fn place(&self) -> Place {
        match self.cover {
            Cover::Full => Place::Gone,
            Cover::Clear => Place::Out,
            Cover::Window if self.start || self.called => Place::Up,
            Cover::Window => Place::Away,
        }
    }

    /// Out of sight on purpose, with no edge either: a full-screen app, or the two seconds after a press on the edge.
    pub fn withdrawn(&self) -> bool {
        self.place() == Place::Gone || self.shape().aside
    }

    /// Whether the pointer is counted as on the dock, a card, or the bottom row.
    pub fn over(&self) -> bool {
        self.over
    }

    fn shape(&self) -> Shape {
        let place = self.place();
        Shape {
            shown: matches!(place, Place::Out | Place::Up),
            // Once the dock is visible its own cells own the bottom row.
            // A separate edge here would swallow a click meant for a cell.
            edge: place == Place::Away && self.edge != Edge::Aside,
            rest: place == Place::Away && self.edge == Edge::Resting,
            leave: place == Place::Up && self.leaving,
            aside: self.cover == Cover::Window && self.edge == Edge::Aside,
        }
    }

    /// Take one event. The orders are in the order to carry them out.
    pub fn on(&mut self, event: Event) -> Vec<Order> {
        let before = *self;
        match event {
            Event::Cover(cover) => {
                if cover != self.cover {
                    // Whatever was going on at the edge belonged to the old window.
                    *self = Hide { cover, start: self.start, over: self.over, ..Hide::default() };
                }
            }
            Event::Start(open) => {
                if open != self.start {
                    self.start = open;
                    // Closing Start with the pointer on the dock leaves the dock up until he leaves it: a menu of the
                    // dock's closes Start to come in front, and mustn't take the dock with it (PixelPerch's issue 357).
                    if !open && self.cover == Cover::Window {
                        self.called = self.over;
                    }
                    self.leaving = false;
                }
            }
            Event::EdgeMove { button } if self.place() == Place::Away => match (self.edge, button) {
                (Edge::Quiet, false) => self.edge = Edge::Resting,
                (Edge::Quiet | Edge::Resting, true) => self.edge = Edge::Refused,
                _ => {}
            },
            Event::EdgeMove { .. } => {}
            Event::EdgeLeave => {
                if matches!(self.edge, Edge::Resting | Edge::Refused) {
                    self.edge = Edge::Quiet;
                }
            }
            Event::EdgePress => {
                if self.place() == Place::Away {
                    self.edge = Edge::Aside;
                }
            }
            Event::Over(over) => {
                self.over = over;
                self.leaving = !over && self.called && !self.start;
            }
            Event::Front => {
                if !self.start {
                    self.called = false;
                    self.leaving = false;
                }
            }
            Event::Done(Wait::Rest, on_row) => {
                if before.shape().rest {
                    self.edge = Edge::Quiet;
                    // Passing over the row on the way somewhere else takes less than the wait.
                    if on_row {
                        self.called = true;
                        self.over = true;
                    }
                }
            }
            Event::Done(Wait::Leave, _) => {
                if self.leaving && !self.over {
                    self.called = false;
                }
                self.leaving = false;
            }
            Event::Done(Wait::Aside, on_row) => {
                if self.edge == Edge::Aside {
                    // Still there after the press: it waits for him to leave the row before trying again.
                    self.edge = if on_row { Edge::Refused } else { Edge::Quiet };
                }
            }
        }
        // Once its windows are gone the pointer can't be on them, and Windows doesn't say it left.
        if !self.shape().shown {
            self.over = false;
        }
        let ended = if let Event::Done(wait, _) = event { Some(wait) } else { None };
        self.orders(&before, ended)
    }

    /// `ended` is a wait that has just run out by itself, so it needs no stopping.
    fn orders(&self, before: &Hide, ended: Option<Wait>) -> Vec<Order> {
        let (was, now) = (before.shape(), self.shape());
        let mut out = Vec::new();
        let waits = [(Wait::Rest, was.rest, now.rest, REST_MS), (Wait::Leave, was.leave, now.leave, LEAVE_MS), (Wait::Aside, was.aside, now.aside, ASIDE_MS)];
        for (wait, was, now, _) in waits {
            if was && !now && ended != Some(wait) {
                out.push(Order::Stop(wait));
            }
        }
        if was.shown && !now.shown {
            // Down in a slide only when it was up because he asked. Behind a new window, or a game, it goes at once.
            out.push(Order::Hide { slide: before.place() == Place::Up && self.place() == Place::Away });
            out.push(Order::Clock(false));
        }
        if was.edge != now.edge {
            out.push(Order::Edge(now.edge));
        }
        if !was.shown && now.shown {
            // Motion is one slide, only when he asks for the dock.
            out.push(Order::Show { slide: self.place() == Place::Up });
            out.push(Order::Clock(true));
        }
        for (wait, was, now, ms) in waits {
            if !was && now {
                out.push(Order::Start(wait, ms));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn behind_a_window() -> Hide {
        let mut h = Hide::default();
        h.on(Event::Cover(Cover::Window));
        h
    }

    fn up() -> Hide {
        let mut h = behind_a_window();
        h.on(Event::EdgeMove { button: false });
        h.on(Event::Done(Wait::Rest, true));
        h
    }

    #[test]
    fn it_starts_out_with_nothing_in_its_way() {
        assert_eq!(Hide::default().place(), Place::Out);
    }

    #[test]
    fn a_maximized_window_sends_it_away_at_once_and_the_edge_listens() {
        let mut h = Hide::default();
        assert_eq!(h.on(Event::Cover(Cover::Window)), [Order::Hide { slide: false }, Order::Clock(false), Order::Edge(true)]);
        assert_eq!(h.place(), Place::Away);
        // The same news again orders nothing.
        assert_eq!(h.on(Event::Cover(Cover::Window)), []);
        // The window is minimized, restored, or closed: the dock is back, with no slide.
        assert_eq!(h.on(Event::Cover(Cover::Clear)), [Order::Edge(false), Order::Show { slide: false }, Order::Clock(true)]);
    }

    #[test]
    fn resting_on_the_bottom_row_for_300_ms_brings_it_up_in_a_slide() {
        let mut h = behind_a_window();
        assert_eq!(h.on(Event::EdgeMove { button: false }), [Order::Start(Wait::Rest, 300)]);
        // More moves along the row don't start it again.
        assert_eq!(h.on(Event::EdgeMove { button: false }), []);
        assert_eq!(h.on(Event::Done(Wait::Rest, true)), [Order::Edge(false), Order::Show { slide: true }, Order::Clock(true)]);
        assert_eq!(h.place(), Place::Up);
    }

    #[test]
    fn passing_over_the_row_on_the_way_somewhere_else_brings_nothing() {
        let mut h = behind_a_window();
        h.on(Event::EdgeMove { button: false });
        assert_eq!(h.on(Event::EdgeLeave), [Order::Stop(Wait::Rest)]);
        assert_eq!(h.place(), Place::Away);
        // Even if the wait's end was already on its way, the pointer isn't on the row any more.
        let mut h = behind_a_window();
        h.on(Event::EdgeMove { button: false });
        assert_eq!(h.on(Event::Done(Wait::Rest, false)), []);
        assert_eq!(h.place(), Place::Away);
        // And it can try again.
        assert_eq!(h.on(Event::EdgeMove { button: false }), [Order::Start(Wait::Rest, 300)]);
    }

    #[test]
    fn a_button_down_or_a_drag_cancels_it_until_the_pointer_has_left_the_row() {
        let mut h = behind_a_window();
        h.on(Event::EdgeMove { button: false });
        assert_eq!(h.on(Event::EdgeMove { button: true }), [Order::Stop(Wait::Rest)]);
        assert_eq!(h.on(Event::EdgeMove { button: false }), [], "the button is up but he never left");
        h.on(Event::EdgeLeave);
        assert_eq!(h.on(Event::EdgeMove { button: false }), [Order::Start(Wait::Rest, 300)]);
        // A drag that arrives with the button already down never starts the wait.
        let mut h = behind_a_window();
        assert_eq!(h.on(Event::EdgeMove { button: true }), []);
        assert_eq!(h.on(Event::EdgeMove { button: false }), []);
    }

    #[test]
    fn a_press_on_the_edge_steps_it_aside_for_two_seconds() {
        let mut h = behind_a_window();
        h.on(Event::EdgeMove { button: false });
        assert_eq!(h.on(Event::EdgePress), [Order::Stop(Wait::Rest), Order::Edge(false), Order::Start(Wait::Aside, 2000)]);
        assert_eq!(h.place(), Place::Away);
        // The watcher mustn't take the missing edge for a broken taskbar.
        assert!(h.withdrawn());
        // It comes back, and with the pointer still there it waits for him to leave before trying again.
        assert_eq!(h.on(Event::Done(Wait::Aside, true)), [Order::Edge(true)]);
        assert!(!h.withdrawn());
        assert_eq!(h.on(Event::EdgeMove { button: false }), []);
        h.on(Event::EdgeLeave);
        assert_eq!(h.on(Event::EdgeMove { button: false }), [Order::Start(Wait::Rest, 300)]);
        // If he'd gone, it's simply ready.
        let mut h = behind_a_window();
        h.on(Event::EdgePress);
        h.on(Event::Done(Wait::Aside, false));
        assert_eq!(h.on(Event::EdgeMove { button: false }), [Order::Start(Wait::Rest, 300)]);
    }

    #[test]
    fn it_goes_400_ms_after_the_pointer_leaves_and_stays_if_he_comes_back() {
        let mut h = up();
        assert_eq!(h.on(Event::Over(false)), [Order::Start(Wait::Leave, 400)]);
        // Back on it in time.
        assert_eq!(h.on(Event::Over(true)), [Order::Stop(Wait::Leave)]);
        assert_eq!(h.place(), Place::Up);
        h.on(Event::Over(false));
        assert_eq!(h.on(Event::Done(Wait::Leave, false)), [Order::Hide { slide: true }, Order::Clock(false), Order::Edge(true)]);
        assert_eq!(h.place(), Place::Away);
    }

    #[test]
    fn it_goes_at_once_when_another_window_comes_to_the_front() {
        let mut h = up();
        assert_eq!(h.on(Event::Front), [Order::Hide { slide: true }, Order::Clock(false), Order::Edge(true)]);
        assert_eq!(h.place(), Place::Away);
        // Out with nothing in its way, a window coming forward changes nothing.
        assert_eq!(Hide::default().on(Event::Front), []);
    }

    #[test]
    fn the_window_going_while_it_is_up_leaves_it_simply_out() {
        let mut h = up();
        h.on(Event::Over(false));
        assert_eq!(h.on(Event::Cover(Cover::Clear)), [Order::Stop(Wait::Leave)]);
        assert_eq!(h.place(), Place::Out);
        assert_eq!(h.on(Event::Done(Wait::Leave, false)), [], "a wait that was already on its way does nothing");
    }

    #[test]
    fn start_brings_it_up_until_start_closes() {
        let mut h = behind_a_window();
        assert_eq!(h.on(Event::Start(true)), [Order::Edge(false), Order::Show { slide: true }, Order::Clock(true)]);
        // The pointer wandering off, or Start itself coming to the front, doesn't send it away.
        assert_eq!(h.on(Event::Over(false)), []);
        assert_eq!(h.on(Event::Front), []);
        assert_eq!(h.on(Event::Start(false)), [Order::Hide { slide: true }, Order::Clock(false), Order::Edge(true)]);
    }

    #[test]
    fn closing_start_with_the_pointer_on_the_dock_keeps_it_until_he_leaves() {
        let mut h = behind_a_window();
        h.on(Event::Start(true));
        h.on(Event::Over(true));
        assert_eq!(h.on(Event::Start(false)), []);
        assert_eq!(h.place(), Place::Up);
        assert_eq!(h.on(Event::Over(false)), [Order::Start(Wait::Leave, 400)]);
        h.on(Event::Done(Wait::Leave, false));
        assert_eq!(h.place(), Place::Away);
    }

    #[test]
    fn in_full_screen_everything_stops_and_nothing_can_call_it() {
        let mut h = up();
        h.on(Event::Over(false));
        assert_eq!(h.on(Event::Cover(Cover::Full)), [Order::Stop(Wait::Leave), Order::Hide { slide: false }, Order::Clock(false)]);
        assert_eq!(h.place(), Place::Gone);
        for event in [Event::EdgeMove { button: false }, Event::EdgePress, Event::Done(Wait::Rest, true), Event::Over(true), Event::Over(false), Event::Front, Event::EdgeLeave] {
            assert_eq!(h.on(event), [], "{event:?}");
            assert_eq!(h.place(), Place::Gone);
        }
        // From nothing in its way, too.
        let mut h = Hide::default();
        assert_eq!(h.on(Event::Cover(Cover::Full)), [Order::Hide { slide: false }, Order::Clock(false)]);
        // He leaves the game for a maximized window: away, not up. For the desktop: out.
        assert_eq!(h.on(Event::Cover(Cover::Window)), [Order::Edge(true)]);
        assert_eq!(h.on(Event::Cover(Cover::Clear)), [Order::Edge(false), Order::Show { slide: false }, Order::Clock(true)]);
    }

    #[test]
    fn start_cant_bring_it_over_a_full_screen_app() {
        let mut h = Hide::default();
        h.on(Event::Cover(Cover::Full));
        assert_eq!(h.on(Event::Start(true)), []);
        assert_eq!(h.place(), Place::Gone);
    }

    #[test]
    fn no_order_ever_starts_a_wait_that_repeats() {
        // Every wait that starts is stopped or ends once: after any run of events, at most one of each is running.
        let events = [
            Event::Cover(Cover::Window),
            Event::EdgeMove { button: false },
            Event::Done(Wait::Rest, true),
            Event::Over(false),
            Event::Over(true),
            Event::Over(false),
            Event::Done(Wait::Leave, false),
            Event::EdgePress,
            Event::Done(Wait::Aside, false),
            Event::Start(true),
            Event::Start(false),
            Event::Cover(Cover::Full),
            Event::Cover(Cover::Clear),
        ];
        let mut h = Hide::default();
        let mut running = std::collections::HashSet::new();
        for event in events {
            if let Event::Done(wait, _) = event {
                running.remove(&format!("{wait:?}"));
            }
            for order in h.on(event) {
                match order {
                    Order::Start(wait, _) => assert!(running.insert(format!("{wait:?}")), "{wait:?} started twice at {event:?}"),
                    Order::Stop(wait) => {
                        running.remove(&format!("{wait:?}"));
                    }
                    _ => {}
                }
            }
        }
        assert!(running.is_empty(), "left running: {running:?}");
    }
}
