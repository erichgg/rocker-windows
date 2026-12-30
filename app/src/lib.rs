//! Lighting and mouse control for one desk, with no account, network code, service, or driver.
//! Start at [`engine::Engine`]; everything else is what it's made of.

/// Decision: the same opt-in that enables private jobs selects the private artwork and shell integrations.
/// `released` only removes the test switches and applies to both distributions.
pub const PRIVATE_BUILD: bool = cfg!(feature = "jobs");

pub mod aura;
pub mod engine;
pub mod error;
pub mod fake;
pub mod hid;
pub mod keys;
pub mod live;
pub mod log;
pub mod look;
pub mod memory;
pub mod mouse;
pub mod onboard;
pub mod pc;
pub mod place;
#[cfg(feature = "jobs")]
#[path = "private-plan-limits.rs"]
pub mod plan_limits;
pub mod razer;
pub mod running_map;
pub mod session;
pub mod settings;
#[cfg(feature = "jobs")]
#[path = "private-t3-later.rs"]
pub mod t3_later;
#[cfg(feature = "jobs")]
#[path = "private-t3-waiting.rs"]
pub mod t3_waiting;
pub mod takeover;
pub mod tune;
pub mod undo;
pub mod win_v;
