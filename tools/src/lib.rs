//! Three tools for Desk Control: volume for the tray panel, the Disk tab, and the Apps tab.
//!
//! This crate reads and changes Windows, and knows nothing about the window. The screens are in ../ui, and the files in
//! ../join fill them in. Nothing here runs until a tool is on screen, and nothing goes on running after it closes.

pub mod apps;
pub mod disk;
pub mod program;
pub mod sound;

/// Where a failure is written down. Desk Control passes its own log.
pub type Log = std::sync::Arc<dyn Fn(&str) + Send + Sync>;

/// One line of a self-check: what was looked at, and how it went. The same shape as This PC's own.
pub type Line = (&'static str, Result<String, String>);

/// Desk Control is on its stand-in lights, so this is a test. What's playing and what's installed are still the PC's own,
/// and nothing a test clicks may change them.
#[cfg(not(feature = "released"))]
pub(crate) fn only_looking() -> bool {
    std::env::var_os("DESK_CONTROL_FAKE").is_some()
}

/// The build that's given out has no test switch. See `released` in ../app/Cargo.toml.
#[cfg(feature = "released")]
pub(crate) fn only_looking() -> bool {
    false
}
