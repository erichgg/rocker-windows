//! Camera, glide, and detail levels from Templum (MIT, see LICENSE in this folder).
#![allow(dead_code)]

mod camera;
mod flight;
mod geometry;
mod lod;


pub use camera::Camera;
pub use flight::CameraFlight;
pub use geometry::{Point, Rect, Size};
pub use lod::{Level, level};
