//! Anchored wheel and button zoom, explicit trips, and grab-and-drag on the same camera.

use crate::{Camera, CameraFlight, Point};

const GLIDE_MS: f64 = 170.;
const SLOWS_IN: f32 = 310.;

pub struct Hand {
    /// Where it's going.
    pub to: Camera,
    /// What's drawn now.
    pub cam: Camera,
    flight: Option<(CameraFlight, f64)>,
    speed: Option<Point>,
    drag: Option<Drag>,
    last: f64,
    manual: bool,
}
struct Drag { from: Point, at: Point, trail: Vec<(f64, Point)>, moved: bool, stopped: bool }

impl Hand {
    pub fn new(cam: Camera) -> Hand { Hand { to: cam, cam, flight: None, speed: None, drag: None, last: 0., manual: false } }

    pub fn zooming(&self) -> bool { self.flight.is_some() }
    pub fn dragging(&self) -> bool { self.drag.is_some() }
    pub fn panning(&self) -> bool { self.drag.as_ref().is_some_and(|d| d.moved) }
    pub fn moving(&self) -> bool { self.flight.is_some() || self.speed.is_some() }

    /// Moves the camera to where it is at `now` (milliseconds).
    pub fn go(&mut self, now: f64) {
        let dt = (now - self.last).clamp(0., 100.) as f32;
        self.last = now;
        if let Some(v) = &mut self.speed {
            // The exact distance for this long, so the path is the same at any frame rate.
            let k = (-dt / SLOWS_IN).exp();
            let d = Point::new(v.x * SLOWS_IN * (1. - k), v.y * SLOWS_IN * (1. - k));
            (v.x, v.y) = (v.x * k, v.y * k);
            let done = v.x.hypot(v.y) < 0.02;
            self.pan(d);
            if done { self.speed = None }
        }
        if let Some((f, start)) = &self.flight {
            let t = ((now - start) / GLIDE_MS).clamp(0., 1.) as f32;
            self.cam = f.at_exact(1. - (1. - t).powi(3));
            if t >= 1. { self.cam = self.to; self.flight = None }
        }
    }

    fn pan(&mut self, d: Point) {
        self.cam.pan_by(d);
        self.to.pan_by(d);
        if let Some((f, _)) = &mut self.flight { f.pan_by(d) }
    }

    /// Goes to a view by itself, about the point given.
    pub fn fly(&mut self, now: f64, to: Camera, about: Point) {
        (self.speed, self.drag, self.manual) = (None, None, false);
        self.to = to;
        self.flight = Some((CameraFlight { from: self.cam, to, pivot: about }, now));
        self.last = now;
    }

    /// The tree moved under the camera: the camera moves with it, so nothing jumps.
    pub fn shift(&mut self, d: Point) {
        let mv = |c: &mut Camera| (c.origin.x, c.origin.y) = (c.origin.x + d.x, c.origin.y + d.y);
        mv(&mut self.cam);
        mv(&mut self.to);
        if let Some((f, _)) = &mut self.flight { mv(&mut f.from); mv(&mut f.to) }
    }

    /// Only turns in the same direction accumulate. A reversal or an interrupted
    /// trip starts at the last drawn frame, including when the pointer moved.
    pub fn wheel(&mut self, now: f64, at: Point, notches: f32, floor: f32) {
        self.speed = None;
        if let Some(d) = &mut self.drag { d.stopped = true }
        let drawn = self.cam.zoom();
        let pending = self.flight.as_ref().filter(|_| self.manual && (self.to.zoom() - drawn) * notches > 0.);
        let base = if pending.is_some() { self.to.zoom() } else { drawn };
        let z = (base * 1.25_f32.powf(notches)).clamp(floor.min(drawn), 3_f32.max(drawn));
        if z == drawn {
            self.flight = None;
            self.to = self.cam;
            return
        }
        // Don't restart a glide at the limit. A new anchor always comes from
        // the picture under the pointer, never the previous destination.
        if z == base && pending.is_some_and(|(f, _)| f.pivot == at) { return }
        let world = self.cam.to_world(at);
        self.to = Camera::unsnapped(Point::new(world.x - at.x / z, world.y - at.y / z), z);
        // With multiple inputs per frame, keep the elapsed time since the last frame.
        let start = pending.map_or(now, |(_, start)| self.last.max(*start));
        self.manual = true;
        self.flight = Some((CameraFlight { from: self.cam, to: self.to, pivot: at }, start));
    }

    /// A grab stops a glide where it is. Returns true if there was one.
    pub fn press(&mut self, now: f64, at: Point) -> bool {
        let stopped = self.moving();
        (self.flight, self.speed) = (None, None);
        self.to = self.cam;
        self.drag = Some(Drag { from: at, at, trail: vec![(now, at)], moved: false, stopped });
        stopped
    }

    pub fn drag(&mut self, now: f64, at: Point) {
        let Some(g) = &mut self.drag else { return };
        // It follows from the first pixel. Under 4 pixels it can still count as a click.
        g.moved |= (at.x - g.from.x).hypot(at.y - g.from.y) >= 4.;
        let d = Point::new(at.x - g.at.x, at.y - g.at.y);
        g.at = at;
        g.trail.push((now, at));
        let old = g.trail.iter().position(|t| now - t.0 <= 70.).unwrap_or(0);
        g.trail.drain(..old);
        self.pan(d);
    }

    /// Lets go. A fast hand leaves it gliding. Returns true if it was a click.
    pub fn release(&mut self, now: f64) -> bool {
        let Some(g) = self.drag.take() else { return false };
        if g.moved {
            let ((t0, a), (t1, b)) = (g.trail[0], *g.trail.last().unwrap());
            if t1 - t0 > 8. && now - t1 < 45. {
                let t = (t1 - t0) as f32;
                self.speed = Some(Point::new((b.x - a.x) / t, (b.y - a.y) / t));
                self.last = now;
            }
        }
        !g.moved && !g.stopped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pinned(cam: Camera, world: Point, at: Point) {
        let p = cam.to_screen(world);
        assert!((p.x - at.x).hypot(p.y - at.y) < 0.01, "{p:?} should stay at {at:?}");
    }

    #[test]
    fn fractional_turns_reanchor_and_reverse_from_the_drawn_frame() {
        let mut h = Hand::new(Camera::default());
        let (a, b) = (Point::new(33., 501.), Point::new(710., 92.));
        h.wheel(0., a, 0.25, 0.1);
        h.go(16.);
        assert!(1. < h.cam.zoom() && h.cam.zoom() < 1.25);
        pinned(h.cam, a, a);
        let world = h.cam.to_world(b);
        h.wheel(20., b, 2., 0.1);
        h.wheel(31., b, 2., 0.1);
        assert!((h.to.zoom() - 1.25_f32.powf(4.25)).abs() < 0.0001);
        h.go(32.);
        pinned(h.cam, world, b);
        let drawn = h.cam;
        h.wheel(33., b, -0.125, 0.1);
        assert_eq!(h.cam, drawn);
        assert!(h.to.zoom() < drawn.zoom());
        for t in [49., 80., 150., 220.] {
            h.go(t);
            assert!(h.cam.zoom() < drawn.zoom());
            pinned(h.cam, world, b);
        }
        assert!(!h.moving());
    }

    #[test]
    fn manual_input_cancels_a_trip_and_drag_catches_zoom_immediately() {
        let mut h = Hand::new(Camera::default());
        let p = Point::new(860., 144.);
        h.fly(0., Camera::unsnapped(Point::new(-500., 500.), 2.95), Point::new(500., 400.));
        h.go(20.);
        let drawn = h.cam;
        h.wheel(22., p, 1., 0.1);
        assert!((h.to.zoom() - drawn.zoom() * 1.25).abs() < 0.0001);
        h.go(38.);
        let world = drawn.to_world(p);
        pinned(h.cam, world, p);
        assert!(h.press(42., p));
        let to = Point::new(p.x - 1., p.y + 1.);
        h.drag(43., to);
        h.go(400.);
        pinned(h.cam, world, to);
        assert!(!h.release(401.));
        assert!(!h.moving());
    }
}
