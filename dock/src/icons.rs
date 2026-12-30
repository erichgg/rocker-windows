//! Real apps' own icons, from the shell, the same pictures Start shows. They're only placed and sized, never
//! recoloured or redrawn: his words were "those icons should stay the way they are and the way they look".
//!
//! Sizing is the mockup's rule (design/windows-look/src/measure.py): find the icon's edges, see how much of that box it
//! fills, and size it so a round icon, a square one, and an uneven one all look the same size in a row.

use std::collections::HashMap;
use std::sync::Arc;

use windows::Win32::UI::Shell::SIIGBF_ICONONLY;

use super::apps;
use super::draw::{Canvas, Picture};

/// The size first asked of the shell, to see where the icon's drawing is inside its picture. It's a size nearly every
/// program has an icon at. Asking for a big one gets a small icon back in a frame when the program has no big one.
const LOOK: i32 = 48;

/// Where an icon's drawing is inside its picture, and how big to show it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    /// How much of the cell's box the drawing's longer side should take, from 0.86 to 1.
    pub fills: f32,
    /// The drawing's longer side, and its middle, as parts of the whole picture.
    pub side: f32,
    pub cx: f32,
    pub cy: f32,
}

pub fn measure(p: &Picture) -> Option<Fit> {
    let (w, h) = (p.wide as usize, p.tall as usize);
    let solid = |x: usize, y: usize| p.pixels[(y * w + x) * 4 + 3] > 40;
    let (mut x0, mut y0, mut x1, mut y1, mut count) = (w, h, 0, 0, 0usize);
    for y in 0..h {
        for x in 0..w {
            if solid(x, y) {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
                count += 1;
            }
        }
    }
    if count == 0 {
        return None;
    }
    let side = (x1 - x0).max(y1 - y0) as f32;
    let filled = count as f32 / (side * side);
    Some(Fit { fills: (0.93 * (0.80 / filled).sqrt()).clamp(0.86, 1.0), side: side / w as f32, cx: (x0 + x1) as f32 / 2.0 / w as f32, cy: (y0 + y1) as f32 / 2.0 / h as f32 })
}

/// The icon as it'll sit in a square cell `px` across.
pub fn fitted(p: &Picture, px: u32) -> Picture {
    let Some(fit) = measure(p) else { return Picture { wide: px, tall: px, pixels: vec![0; (px * px * 4) as usize] } };
    let size = px as f32 * fit.fills / fit.side;
    let mut c = Canvas::new(px as i32, px as i32);
    let whole = |v: f32| (v * 16.0).round() / 16.0;
    c.picture_fit(p, whole(px as f32 / 2.0 - fit.cx * size), whole(px as f32 / 2.0 - fit.cy * size), size, size * p.tall as f32 / p.wide as f32);
    Picture { wide: px, tall: px, pixels: c.px.iter().flat_map(|v| [(v >> 16) as u8, (v >> 8) as u8, *v as u8, (v >> 24) as u8]).collect() }
}

// Some shell thumbnails surround a small icon with a faint full-size frame. Counting
// the pixels occupied by the artwork keeps the frame from winning on size alone.
fn artwork(p: &Picture) -> usize {
    p.pixels.chunks_exact(4).filter(|c| c[3] >= 128).count()
}

/// Quick also shows older programs with only a small bitmap. Interpolate their premultiplied
/// colours at each destination pixel centre. The dock's area filter is for shrinking artwork.
fn large_tile(p: &Picture, px: u32) -> Option<Picture> {
    let fit = measure(p)?;
    let step = fit.side * p.wide as f32 / (px as f32 * fit.fills);
    if step >= 1.0 { return Some(fitted(p, px)); }
    let axis = |v: u32, middle: f32, extent: u32| {
        let at = (v as f32 + 0.5 - px as f32 / 2.0) * step + middle * extent as f32 - 0.5;
        (at.floor() as i32, at.floor() as i32 + 1, at - at.floor())
    };
    let mut pixels = Vec::with_capacity((px * px * 4) as usize);
    for y in 0..px {
        let (top, bottom, dy) = axis(y, fit.cy, p.tall);
        for x in 0..px {
            let (left, right, dx) = axis(x, fit.cx, p.wide);
            for channel in 0..4 {
                let get = |u: i32, v: i32| {
                    if u as u32 >= p.wide || v as u32 >= p.tall { return 0.0; }
                    p.pixels[((v as u32 * p.wide + u as u32) * 4 + channel) as usize] as f32
                };
                let row = |v| get(left, v) * (1.0 - dx) + get(right, v) * dx;
                pixels.push((row(top) * (1.0 - dy) + row(bottom) * dy).round() as u8);
            }
        }
    }
    Some(Picture { wide: px, tall: px, pixels })
}

/// Icons by what the shell calls the thing and the size wanted, so each is fetched once.
#[derive(Default)]
pub struct Icons {
    kept: HashMap<(String, u32), Option<Arc<Picture>>>,
}

impl Icons {
    /// `shell_name` is a program's path, or `shell:AppsFolder\` and an app's ID. Needs COM on this thread.
    pub fn get(&mut self, shell_name: &str, px: u32) -> Option<Arc<Picture>> {
        self.kept.entry((shell_name.to_owned(), px)).or_insert_with(|| fetch(shell_name, px).map(Arc::new)).clone()
    }

    /// Quick needs the best available source even when the shell refuses the exact size.
    /// A small icon can arrive centred in a 256px transparent square. Fit the actual artwork.
    pub fn large(&mut self, shell_name: &str, px: u32) -> Option<Arc<Picture>> {
        self.kept.entry((shell_name.to_owned(), px)).or_insert_with(|| {
            let source = match ask(shell_name, 256) {
                Some(p) if artwork(&p) * 10 >= (p.wide * p.tall) as usize => p,
                other => ask(shell_name, LOOK).filter(|p| artwork(p) > 0).or(other)?,
            };
            large_tile(&source, px).map(Arc::new)
        }).clone()
    }

    /// Forget every icon, after the screen's scaling changes.
    pub fn clear(&mut self) {
        self.kept.clear();
    }
}

fn ask(shell_name: &str, px: i32) -> Option<Picture> {
    let p = apps::picture(shell_name, px, px, SIIGBF_ICONONLY).ok()?;
    Some(Picture { wide: p.wide, tall: p.tall, pixels: p.pixels })
}

/// The shell is asked twice. First for a look at the icon, to measure it. Then for the icon at exactly the size it
/// will be shown, so Windows makes it from the best picture the app has and nothing here resizes it.
fn fetch(shell_name: &str, px: u32) -> Option<Picture> {
    let look = ask(shell_name, LOOK)?;
    let Some(fit) = measure(&look) else { return Some(fitted(&look, px)) };
    let whole = (px as f32 * fit.fills / fit.side).round() as i32;
    let exact = match ask(shell_name, whole) {
        Some(p) if p.wide as i32 == whole && p.tall as i32 == whole => p,
        _ => return Some(fitted(&look, px)),
    };
    // Its drawing's middle goes in the middle of the cell, on whole pixels.
    let mut c = Canvas::new(px as i32, px as i32);
    c.picture(&exact, (px as f32 / 2.0 - fit.cx * whole as f32).round() as i32, (px as f32 / 2.0 - fit.cy * whole as f32).round() as i32);
    Some(Picture { wide: px, tall: px, pixels: c.px.iter().flat_map(|v| [(v >> 16) as u8, (v >> 8) as u8, *v as u8, (v >> 24) as u8]).collect() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(size: u32, inset: u32, round: bool) -> Picture {
        let mut pixels = vec![0u8; (size * size * 4) as usize];
        let (mid, r) = (size as f32 / 2.0, (size / 2 - inset) as f32);
        for y in inset..size - inset {
            for x in inset..size - inset {
                let far = (x as f32 + 0.5 - mid).hypot(y as f32 + 0.5 - mid);
                if !round || far <= r {
                    pixels[((y * size + x) * 4) as usize..][..4].copy_from_slice(&[200, 100, 50, 255]);
                }
            }
        }
        Picture { wide: size, tall: size, pixels }
    }

    #[test]
    fn a_square_icon_is_shown_smaller_than_a_round_one() {
        let (sq, rd) = (measure(&square(64, 0, false)).unwrap(), measure(&square(64, 0, true)).unwrap());
        assert_eq!(sq.fills, 0.86, "a full square is the smallest");
        assert!(rd.fills > sq.fills && rd.fills <= 1.0, "a circle fills less of its box, so it's drawn bigger: {}", rd.fills);
        assert_eq!((sq.cx, sq.cy, sq.side), (0.5, 0.5, 1.0));
    }

    #[test]
    fn empty_edges_in_the_picture_dont_make_the_icon_smaller() {
        // The same square with a wide clear border comes out the same size in the cell.
        let (tight, loose) = (fitted(&square(64, 0, false), 40), fitted(&square(64, 16, false), 40));
        let solid = |p: &Picture| p.pixels.chunks(4).filter(|c| c[3] > 128).count();
        let (a, b) = (solid(&tight), solid(&loose));
        assert!((a as i32 - b as i32).abs() < 80, "{a} and {b}");
        // 0.86 of 40 is 34.4 across.
        assert!((a as f32).sqrt() > 33.0 && (a as f32).sqrt() < 36.0, "{a}");
        assert_eq!(&tight.pixels[(20 * 40 + 20) * 4..][..4], &[200, 100, 50, 255], "its colours are untouched");
    }

    #[test]
    fn quick_downsamples_large_art_and_smooths_small_sources_without_dark_edges() {
        let big = square(256, 20, true);
        assert_eq!(large_tile(&big, 84), Some(fitted(&big, 84)));
        let small = large_tile(&square(32, 2, true), 84).unwrap();
        let pixels = small.pixels.chunks_exact(4);
        assert!(pixels.clone().any(|c| (32..224).contains(&c[3])));
        assert!(pixels.clone().all(|c| c[0] <= c[3]));
        assert_eq!(pixels.last().unwrap(), [0; 4]);
    }

    #[test]
    fn a_clear_picture_gives_a_clear_cell() {
        let nothing = Picture { wide: 8, tall: 8, pixels: vec![0; 256] };
        assert_eq!(measure(&nothing), None);
        assert!(fitted(&nothing, 40).pixels.iter().all(|v| *v == 0));
    }
}
