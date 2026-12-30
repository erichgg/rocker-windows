//! Rocker's dock: two floating pieces at the bottom of the screen, as design/windows-look/DOCK.md draws them.
//!
//! It acts on Windows' events and never on a timer, apart from one wake-up a minute for the clock while it shows.
//! It's its own program, it never takes the keyboard, and the watcher owns the taskbar handover.

pub mod actions;
pub mod bar;
pub mod called;
pub mod count;
pub mod cover;
pub mod draw;
pub mod group;
pub mod hide;
pub mod host;
pub mod icons;
pub mod list;
pub mod live;
pub mod look;
pub mod made;
pub mod model;
pub mod names;
pub mod pins;
mod overflow;
mod peek;
pub mod popup;
pub mod real;
pub mod recovery;
mod reservation;
pub mod run;
pub mod scene;
pub mod show;
pub mod times;
pub mod watch;
mod taskbar;
pub mod watcher;

/// Apps, their pictures, and their windows, from the shell. This is search's own file, shared and not copied, so the
/// two can't drift apart. It asks for `crate::wide` and `serde_json`, and nothing else of search's.
#[allow(dead_code)]
#[path = "../../search/src/apps.rs"]
pub mod apps;

/// Text as Windows wants it: 16 bits a letter, ending in a zero.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
