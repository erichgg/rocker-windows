//! The lights on the memory sticks, for Desk Control. This side holds no rights: it starts the helper's service and asks it for
//! one of a few fixed things. What the helper may do on the wires is in `helper/guard.rs`. How it joins the app is in JOIN.md.

pub mod games;
pub mod wire;

mod link;
mod ram;

pub use link::{Link, Service, once as ask_at};
pub use ram::{Made, Ram, Trouble};
pub use wire::{Rgb, Seen, Show, Speed};
