//! Three tools for Desk Control: volume for the tray panel, the Disk tab, and the Apps tab.
//!
//! This crate reads and changes Windows, and knows nothing about the window. The screens are in ../ui, and the files in
//! ../join fill them in. Nothing here runs until a tool is on screen, and nothing goes on running after it closes.

pub mod apps;
pub mod disk;
pub mod program;
pub mod sound;

impl sound::Now {
    /// The shorter screen label and the full spoken name, for the same output.
    pub fn output_labels(&self) -> (&str, &str) {
        let Some(id) = &self.output else { return ("Everything", "Everything") };
        let Some(current) = self.outputs.iter().find(|o| &o.id == id && !o.name.trim().is_empty()) else {
            return ("Default output", "Default output");
        };
        let short = current.short().trim();
        let full = current.name.trim();
        if short.is_empty() || self.outputs.iter().any(|o| &o.id != id && o.short().trim().eq_ignore_ascii_case(short)) {
            (full, full)
        } else {
            (short, full)
        }
    }
}

#[test]
fn the_output_label_disambiguates_matching_names_and_follows_the_device() {
    let mut now = sound::Now::default();
    assert_eq!(now.output_labels(), ("Everything", "Everything"));
    now.output = Some("a".into());
    assert_eq!(now.output_labels(), ("Default output", "Default output"));
    now.outputs.push(sound::Output { id: "a".into(), name: "Speakers, USB".into(), level: None });
    assert_eq!(now.output_labels(), ("Speakers", "Speakers, USB"));
    now.outputs.push(sound::Output { id: "b".into(), name: "Speakers, Monitor".into(), level: None });
    assert_eq!(now.output_labels(), ("Speakers, USB", "Speakers, USB"));
    now.output = Some("b".into());
    assert_eq!(now.output_labels(), ("Speakers, Monitor", "Speakers, Monitor"));
}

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
