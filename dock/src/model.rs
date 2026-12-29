//! What the dock shows, as plain facts. Nothing here touches Windows, so tests build these by hand.

use std::sync::Arc;

use crate::draw::Picture;
use crate::look::{Look, Mark};

/// What stands for an app: one of our own marks, or the app's own icon, untouched.
#[derive(Clone, Debug, PartialEq)]
pub enum Face {
    Ours(Mark),
    Real(Arc<Picture>),
    /// Not known yet. A plain square holds its place.
    Blank,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Win {
    pub id: isize,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    /// What groups its windows: the app's own ID, or its program's path.
    pub key: String,
    pub name: String,
    pub face: Face,
    pub pinned: bool,
    /// Oldest first.
    pub windows: Vec<Win>,
    /// One of its windows is the one in front.
    pub front: bool,
    /// One of its windows is flashing for him.
    pub wants: bool,
}

impl App {
    pub fn open(&self) -> bool {
        !self.windows.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mic {
    /// An app has the mic open and it isn't muted. `more` is how many other apps do too.
    Listening { app: String, face: Face, more: usize },
    Quiet,
    /// Only Discord has the mic open. What's known about his mute there, in the panel's words.
    Discord(String),
    Muted,
    /// It can't be read. Treated as on, so he's never told he's safe when he might not be.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Net {
    Wired,
    Wifi,
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub mic: Mic,
    pub net: Net,
    /// "Ethernet, connected"
    pub net_words: String,
    /// "Speakers, 72"
    pub sound_words: String,
    pub sound_muted: bool,
    /// In Windows' own format: "2:45 PM" and "Sat, Dec 26".
    pub time: String,
    pub date: String,
    /// "Saturday, December 26, 2026"
    pub date_long: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CellId {
    Start,
    Rocker,
    /// By its place in `View::apps`.
    App(usize),
    /// The "+4" at the end, when more apps are open than fit.
    More,
    Arrow,
    Quick,
    Bell,
    Clock,
}

/// Rocker's text size setting. Only words grow with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextSize {
    Normal,
    Large,
    Largest,
}

impl TextSize {
    pub fn times(self) -> f32 {
        match self {
            TextSize::Normal => 1.0,
            TextSize::Large => 1.14,
            TextSize::Largest => 1.29,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub apps: Vec<App>,
    pub status: Status,
    pub look: Look,
    /// The screen's scaling: 1.0 at 100%.
    pub scale: f32,
    pub text: TextSize,
    pub pointer: Option<CellId>,
    pub pressed: Option<CellId>,
    pub start_open: bool,
    pub rocker_open: bool,
    pub rocker_front: bool,
    pub solid: bool,
}

/// A box on the screen, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn right(self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(self) -> i32 {
        self.y + self.h
    }

    pub fn holds(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    pub fn touches(self, other: Rect) -> bool {
        self.x < other.right() && other.x < self.right() && self.y < other.bottom() && other.y < self.bottom()
    }
}
