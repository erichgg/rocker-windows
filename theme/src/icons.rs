//! Our own icons, drawn at exactly the size that's asked for, in whatever colours the theme has. The shapes are from
//! design/brand2/src/icons.mjs. Other people's programs keep the icons they came with.

use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};
use zeno::{Command, Fill, Mask, PathData, Point, Transform};

use crate::{Look, Rgb};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    Rocker,
    TaskManager,
    Search,
    Volume,
    Mic,
    Disk,
    Clipboard,
}

/// Straight edges in the drawing, which are moved to whole pixels so they stay sharp at every size.
enum Edge {
    At(f32),
    /// This far after the last one, and never less than that many pixels: the gap between the two pieces has to show.
    After(f32),
    /// The twin of one on the other side, so the drawing stays even.
    Twin(f32),
}
use Edge::*;

/// On a grid of 16 by 16. `lit` and `body` are the two pieces.
struct Shape {
    lit: &'static str,
    body: &'static str,
    /// The two pieces are one shape, parted by a gap that rises the way the rocker's does. This is how far down the gap is.
    cut: Option<f32>,
    x: &'static [Edge],
    y: &'static [Edge],
}

impl Tool {
    pub const ALL: [Tool; 7] = [Tool::Rocker, Tool::TaskManager, Tool::Search, Tool::Volume, Tool::Mic, Tool::Disk, Tool::Clipboard];

    fn shape(self) -> Shape {
        match self {
            Tool::Rocker => Shape {
                // The stem and the outside of the bowl span x=4..12, centred
                // on the runner at x=8. The diagonal leg extends to x=12.36.
                lit: "M4 1H8.92C10.81 1 12 2.43 12 4.19C12 5.48 11.24 6.57 10.10 7.08L12.36 10.44H9.16L7.27 7.46H6.75V10.44H4ZM6.75 3.23V5.16H8.24C8.83 5.16 9.19 4.78 9.19 4.19C9.19 3.6 8.83 3.23 8.24 3.23Z",
                body: "M2.79 10.89C4.24 12.2 6.1 13 8 13C9.9 13 11.76 12.2 13.21 10.89A1 1 0 0 1 14.55 12.37C12.77 13.98 10.45 15 8 15C5.55 15 3.23 13.98 1.45 12.37A1 1 0 0 1 2.79 10.89Z",
                cut: None,
                x: &[At(0.0), At(16.0)],
                y: &[At(0.0), At(16.0)],
            },
            Tool::TaskManager => Shape {
                lit: "M2 1H14Q16 1 16 3V10Q16 12 14 12H2Q0 12 0 10V3Q0 1 2 1Z",
                body: "M5 14H11Q12 14 12 15T11 16H5Q4 16 4 15T5 14Z",
                cut: Some(-1.0),
                x: &[At(0.0), At(4.0), Twin(12.0), At(16.0)],
                y: &[At(0.0), At(1.0), At(12.0), After(2.0), At(16.0)],
            },
            Tool::Search => Shape {
                lit: "M6.5 0A6.5 6.5 0 1 1 6.5 13A6.5 6.5 0 1 1 6.5 0ZM6.5 3A3.5 3.5 0 1 0 6.5 10A3.5 3.5 0 1 0 6.5 3Z",
                body: "M11.2 9.1L15.5 13.4Q16.5 14.5 15.5 15.5T13.4 15.5L9.1 11.2Z",
                cut: Some(-2.8),
                x: &[At(0.0), At(16.0)],
                y: &[At(0.0), At(16.0)],
            },
            Tool::Volume => Shape {
                lit: "M11 2Q16 3.2 16 8T11 14V11Q13 10.4 13 8T11 5Z",
                body: "M0 6.5Q0 5 1.5 5H3.6L7.2 1.7Q9 0 9 2.4V13.6Q9 16 7.2 14.3L3.6 11H1.5Q0 11 0 9.5Z",
                cut: None,
                x: &[At(0.0), At(9.0), After(2.0), At(16.0)],
                y: &[At(0.0), At(5.0), Twin(11.0), At(16.0)],
            },
            Tool::Mic => Shape {
                lit: "M5 3A3 3 0 0 1 11 3V6A3 3 0 0 1 5 6Z",
                body: "M1 6H3Q3 11 8 11T13 6H15Q15 11.9 9.5 12.8V14H11Q12 14 12 15T11 16H5Q4 16 4 15T5 14H6.5V12.8Q1 11.9 1 6Z",
                cut: None,
                x: &[At(0.0), At(1.0), After(2.0), After(2.0), At(6.5), Twin(9.5), Twin(11.0), Twin(13.0), Twin(15.0), At(16.0)],
                y: &[At(0.0), At(6.0), At(14.0), At(16.0)],
            },
            Tool::Disk => Shape {
                lit: "M9 0A7 7 0 0 1 16 7H10.2Q9 7 9 5.8Z",
                body: "M7 2.1A6.9 6.9 0 1 0 13.9 9H8.5Q7 9 7 7.5Z",
                cut: None,
                x: &[At(0.0), At(7.0), After(2.0), At(16.0)],
                y: &[At(0.0), At(7.0), After(2.0), At(16.0)],
            },
            Tool::Clipboard => Shape {
                lit: "M5 2Q5 0 7 0H9Q11 0 11 2V5H5Z",
                body: "M1 4Q1 2 3 2V5Q3 7 5 7H11Q13 7 13 5V2Q15 2 15 4V14Q15 16 13 16H3Q1 16 1 14Z",
                cut: None,
                x: &[At(0.0), At(1.0), After(2.0), After(2.0), Twin(11.0), Twin(13.0), Twin(15.0), At(16.0)],
                y: &[At(0.0), At(2.0), At(5.0), After(2.0), At(16.0)],
            },
        }
    }
}

/// The basic Windows items restyled in the approved dock and Start design.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Basic { Explorer, Settings, Terminal, RecycleBin, File, Picture, Code }

impl Basic {
    /// Path and whether it takes the accent. Both pieces use the 16 px design grid.
    pub fn parts(self) -> &'static [(&'static str, bool)] {
        match self {
            Self::Explorer => &[("M0 3Q0 1 2 1H5Q6 1 6.7 1.8L7.8 3H14Q16 3 16 5V5.5H0Z", true), ("M0 7.5H16V13Q16 15 14 15H2Q0 15 0 13Z", false)],
            Self::Settings => &[
                ("M8 5.9A2.1 2.1 0 1 1 8 10.1A2.1 2.1 0 1 1 8 5.9Z", true),
                ("M6.37 2.12L6.49 0.14L9.51 0.14L9.63 2.12L11.01 2.69L12.49 1.38L14.62 3.51L13.31 4.99L13.88 6.37L15.86 6.49L15.86 9.51L13.88 9.63L13.31 11.01L14.62 12.49L12.49 14.62L11.01 13.31L9.63 13.88L9.51 15.86L6.49 15.86L6.37 13.88L4.99 13.31L3.51 14.62L1.38 12.49L2.69 11.01L2.12 9.63L0.14 9.51L0.14 6.49L2.12 6.37L2.69 4.99L1.38 3.51L3.51 1.38L4.99 2.69ZM8 3.9A4.1 4.1 0 1 0 8 12.1A4.1 4.1 0 1 0 8 3.9Z", false),
            ],
            Self::Terminal => &[("M2 1H14Q16 1 16 3V13Q16 15 14 15H2Q0 15 0 13V3Q0 1 2 1ZM2 4.5V13H14V4.5Z M9.4 10.4H12.6V12H9.4Z", false), ("M3.4 6.4L5 5.2L9 8.75L5 12.3L3.4 11.1L6.1 8.75Z", true)],
            Self::RecycleBin => &[("M5 1.5Q5 0 6.5 0H9.5Q11 0 11 1.5H13.5Q15 1.5 15 3V4H1V3Q1 1.5 2.5 1.5Z", true), ("M2 6H14L13.2 14.1Q13 16 11.1 16H4.9Q3 16 2.8 14.1Z", false)],
            Self::File => &[("M9 0L14 5V6H10.5Q9 6 9 4.5Z", true), ("M2 2Q2 0 4 0H7V5Q7 8 10 8H14V14Q14 16 12 16H4Q2 16 2 14Z", false)],
            Self::Picture => &[("M11.5 1A3 3 0 1 1 11.5 7A3 3 0 1 1 11.5 1Z", true), ("M0 11.5L4.4 6.6Q5.2 5.8 6 6.6L9.3 10.2L10.7 9Q11.5 8.3 12.3 9L16 12.4V13Q16 15 14 15H2Q0 15 0 13Z", false)],
            Self::Code => &[("M5.4 2L3.8 .9L-.6 7.2Q-1 8 -.6 8.8L3.8 15.1L5.4 14L1.4 8Z", true), ("M10.6 2L12.2 .9L16.6 7.2Q17 8 16.6 8.8L12.2 15.1L10.6 14L14.6 8Z", false)],
        }
    }

    pub fn colours(look: &Look) -> [Rgb; 2] {
        let p = look.colours;
        // Rocker's own mark doesn't follow the theme, so the body comes from a tool that does.
        let body = look.mark(Tool::Search, p.dark)[1];
        [if p.dark { p.hot } else { p.hot_text }, body]
    }

    pub fn icon(self, look: &Look, size: u32) -> Icon {
        let [lit, body] = Self::colours(look);
        let scale = size as f32 / if self == Self::Code { 18.0 } else { 16.0 };
        let inset = if self == Self::Code { scale } else { 0.0 };
        let transform = Transform::new(scale, 0.0, 0.0, scale, inset, inset);
        let mut rgba = vec![0u8; size as usize * size as usize * 4];
        for &(path, is_lit) in self.parts() {
            let Rgb(r, g, b) = if is_lit { lit } else { body };
            let mask = Mask::new(path).style(Fill::EvenOdd).transform(Some(transform)).size(size, size).render().0;
            for (pixel, alpha) in rgba.chunks_exact_mut(4).zip(mask) {
                if alpha != 0 { pixel.copy_from_slice(&[r, g, b, alpha]); }
            }
        }
        Icon { size, rgba }
    }
}

/// Where each edge goes at this size: its place in the drawing, and its pixel.
fn places(edges: &[Edge], n: f32) -> Vec<(f32, f32)> {
    let near = |v: f32| (v * n / 16.0 + 0.5).floor();
    let mut out: Vec<(f32, f32)> = Vec::new();
    for edge in edges {
        let last = out.last().copied().unwrap_or((0.0, 0.0));
        let at = match *edge {
            At(0.0) => (0.0, 0.0),
            At(v) if v == 16.0 => (16.0, n),
            At(v) => (v, near(v).max(last.1 + 1.0)),
            After(gap) => (last.0 + gap, last.1 + near(gap).max(gap)),
            Twin(v) => {
                let twin = out.iter().find(|o| o.0 == 16.0 - v).map_or_else(|| near(16.0 - v).max(1.0), |o| o.1);
                (v, n - twin)
            }
        };
        out.push(at);
    }
    out
}

fn fit(v: f32, to: &[(f32, f32)], n: f32) -> f32 {
    match to.windows(2).find(|w| (w[0].0..=w[1].0).contains(&v)) {
        Some(w) => w[0].1 + (v - w[0].0) * (w[1].1 - w[0].1) / (w[1].0 - w[0].0),
        // Only the cuts go past the edge of the drawing.
        None => v * n / 16.0,
    }
}

/// How much of each pixel is inside this path, from 0 to 255.
fn cover(path: &str, x: &[(f32, f32)], y: &[(f32, f32)], size: u32) -> Vec<u8> {
    let at = |p: Point| Point::new(fit(p.x, x, size as f32), fit(p.y, y, size as f32));
    let moved: Vec<Command> = path
        .commands()
        .map(|c| match c {
            Command::MoveTo(a) => Command::MoveTo(at(a)),
            Command::LineTo(a) => Command::LineTo(at(a)),
            Command::QuadTo(a, b) => Command::QuadTo(at(a), at(b)),
            Command::CurveTo(a, b, c) => Command::CurveTo(at(a), at(b), at(c)),
            Command::Close => Command::Close,
        })
        .collect();
    Mask::new(&moved).style(Fill::EvenOdd).size(size, size).render().0
}

/// One picture of an icon.
#[derive(Clone)]
pub struct Icon {
    pub size: u32,
    /// Four bytes a pixel: red, green, blue, and how solid. The colour isn't multiplied by it.
    pub rgba: Vec<u8>,
}

/// A tool's icon for something dark or something light.
pub fn icon(tool: Tool, look: &Look, on_dark: bool, size: u32) -> Icon {
    draw(tool, look.mark(tool, on_dark), size)
}

/// The same, with a dot in the top right corner in the body's colour, and a clear gap cut round it.
///
/// Decision (28 December 2026): never the accent. The letter already is that in most themes, and the two run together at 16.
pub fn icon_with_dot(tool: Tool, look: &Look, on_dark: bool, size: u32) -> Icon {
    let mut icon = icon(tool, look, on_dark, size);
    let n = size as f32;
    // Whole pixels, and tight in the corner. At 16 the dot is 5 across.
    let r = if size > 16 { (n * 0.3).round() / 2.0 } else { 2.5 };
    let (dot, clear) = (disc(size, n - r, r, r), disc(size, n - r, r, r + (n / 16.0).max(1.0)));
    let Rgb(red, green, blue) = look.mark(tool, on_dark)[1];
    for ((p, dot), clear) in icon.rgba.chunks_exact_mut(4).zip(dot).zip(clear) {
        let under = p[3] as f32 / 255.0 * (1.0 - clear);
        let all = under + dot;
        for (c, over) in p.iter_mut().zip([red, green, blue]) {
            *c = if all > 0.0 { ((*c as f32 * under + over as f32 * dot) / all).round() as u8 } else { 0 };
        }
        p[3] = (all.min(1.0) * 255.0).round() as u8;
    }
    icon
}

/// How much of each pixel is inside a circle, from 0 to 1.
fn disc(size: u32, x: f32, y: f32, r: f32) -> Vec<f32> {
    const EACH: u32 = 16;
    let at = |pixel: u32, step: u32| pixel as f32 + (step as f32 + 0.5) / EACH as f32;
    (0..size * size).map(|i| {
        let inside = (0..EACH * EACH).filter(|s| {
            let (dx, dy) = (at(i % size, s % EACH) - x, at(i / size, s / EACH) - y);
            dx * dx + dy * dy <= r * r
        });
        inside.count() as f32 / (EACH * EACH) as f32
    }).collect()
}

fn draw(tool: Tool, [lit, body]: [Rgb; 2], size: u32) -> Icon {
    let shape = tool.shape();
    let (x, y) = (places(shape.x, size as f32), places(shape.y, size as f32));
    let cover = |path: &str| cover(path, &x, &y, size);
    let times = |a: Vec<u8>, b: Vec<u8>| -> Vec<u8> { a.iter().zip(b).map(|(a, b)| (*a as u32 * b as u32 / 255) as u8).collect() };
    let (lit_part, body_part) = match shape.cut {
        None => (cover(shape.lit), cover(shape.body)),
        Some(d) => {
            let whole = cover(shape.lit);
            let above = cover(&format!("M-2 -4H20V{}L5.43 {}Q3.72 {} 2 {}H-2Z", 3.27 + d, 8.39 + d, 9.0 + d, 9.0 + d));
            let below = cover(&format!("M-2 20V{}H2Q4.08 {} 6.1 {}L20 {}V20Z", 11.0 + d, 11.0 + d, 10.28 + d, 5.35 + d));
            let body = times(whole.clone(), below).iter().zip(cover(shape.body)).map(|(a, b)| (*a).max(b)).collect();
            (times(whole, above), body)
        }
    };
    let rgba = lit_part.iter().zip(&body_part).flat_map(|(&l, &b)| {
        let (l, b) = (l as u32, b as u32);
        let mix = |x: u8, y: u8| ((x as u32 * l + y as u32 * b + (l + b) / 2) / (l + b).max(1)) as u8;
        [mix(lit.0, body.0), mix(lit.1, body.1), mix(lit.2, body.2), (l + b).min(255) as u8]
    });
    Icon { size, rgba: rgba.collect() }
}

impl Icon {
    /// For Windows. Whoever asks for one owns it, and ends it with DestroyIcon.
    pub fn handle(&self) -> windows::core::Result<HICON> {
        let size = self.size as i32;
        let blue_first: Vec<u8> = self.rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
        unsafe {
            let mut head = BITMAPINFO::default();
            head.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: size, biHeight: -size, biPlanes: 1, biBitCount: 32, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            let colour = CreateDIBSection(None, &head, DIB_RGB_COLORS, &mut bits, None, 0)?;
            std::ptr::copy_nonoverlapping(blue_first.as_ptr(), bits as *mut u8, blue_first.len());
            let mask = CreateBitmap(size, size, 1, 1, None);
            let icon = CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmColor: colour, hbmMask: mask, ..Default::default() });
            let _ = (DeleteObject(colour.into()), DeleteObject(mask.into()));
            icon
        }
    }

    pub fn png(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut to = png::Encoder::new(&mut out, self.size, self.size);
        to.set_color(png::ColorType::Rgba);
        to.set_depth(png::BitDepth::Eight);
        let mut to = to.write_header().expect("a picture in memory");
        to.write_image_data(&self.rgba).expect("a picture in memory");
        to.finish().expect("a picture in memory");
        out
    }
}

/// 16 to 32 are what the taskbar's corner uses from 100% to 200%.
pub const SIZES: [u32; 11] = [16, 20, 24, 28, 32, 40, 48, 56, 64, 128, 256];

/// An .ico with every size, for a shortcut or the program itself.
pub fn icon_file(tool: Tool, look: &Look, on_dark: bool) -> Vec<u8> {
    let pictures = SIZES.map(|n| (n, icon(tool, look, on_dark, n).png()));
    let mut out: Vec<u8> = [0u16, 1, pictures.len() as u16].iter().flat_map(|v| v.to_le_bytes()).collect();
    let mut at = 6 + 16 * pictures.len();
    for (n, picture) in &pictures {
        out.extend([*n as u8, *n as u8, 0, 0, 1, 0, 32, 0]); // 256 is written as 0
        out.extend([picture.len() as u32, at as u32].iter().flat_map(|v| v.to_le_bytes()));
        at += picture.len();
    }
    pictures.iter().for_each(|(_, picture)| out.extend(picture));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Chosen;

    #[test]
    fn the_letter_and_runner_match_the_embedded_windows_icons() {
        let look = Chosen::default().look_in(true);
        for (dark, file) in [(true, "icon.ico"), (false, "icon-on-light.ico")] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/brand").join(file);
            assert!(icon_file(Tool::Rocker, &look, dark) == std::fs::read(path).unwrap(), "regenerate {file}");
        }
        for tool in Tool::ALL.into_iter().filter(|t| *t != Tool::Rocker) {
            let file = format!("{tool:?}.ico").to_lowercase();
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/brand").join(&file);
            assert!(icon_file(tool, &look, true) == std::fs::read(path).unwrap(), "regenerate {file}");
        }
    }

    /// The sizes come from the picture he said yes to: 5, 6, 7, and 10 across at 100%, 125%, 150%, and 200%.
    #[test]
    fn the_dot_is_the_size_he_approved_and_never_touches_the_letter() {
        let look = Chosen::default().look_in(true);
        for dark in [true, false] {
            for (n, across) in [(16, 5), (20, 6), (24, 7), (32, 10)] {
                let (plain, dotted) = (icon(Tool::Rocker, &look, dark, n), icon_with_dot(Tool::Rocker, &look, dark, n));
                let at = |i: &Icon, x: u32, y: u32| -> [u8; 4] { i.rgba[((y * n + x) * 4) as usize..][..4].try_into().unwrap() };
                let Rgb(r, g, b) = look.mark(Tool::Rocker, dark)[1];
                assert_eq!(at(&dotted, n - across / 2 - 1, across / 2), [r, g, b, 255], "the middle at {n}");
                assert_eq!((0..n).filter(|&x| at(&dotted, x, across / 2)[3] > 0 && x >= n - across).count() as u32, across, "how wide at {n}");
                assert!(at(&dotted, n - across - 1, across / 2)[3] < 128, "the gap at {n}");
                // Everything away from the dot is the icon as it was.
                for y in 0..n {
                    for x in 0..n {
                        if x + across + 3 < n || y > across + 3 {
                            assert_eq!(at(&plain, x, y)[3], at(&dotted, x, y)[3], "{x},{y} at {n}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn rocker_stands_upright_over_a_level_runner_with_clear_edges() {
        let look = Chosen::default().look_in(true);
        for n in SIZES {
            let picture = icon(Tool::Rocker, &look, true, n);
            let alpha = |x: u32, y: u32| picture.rgba[((y*n+x)*4+3) as usize];
            let left = |y| (0..n).find(|&x| alpha(x, y) >= 128);
            assert_eq!(left(2*n/16), left(9*n/16), "upright stem at {n}");
            assert!(alpha(5*n/16, 5*n/16) > 200, "stem at {n}");
            // Sample inside the counter, clear of the curved right edge at 16px.
            assert_eq!(alpha(n/2 - 1, n/4), 0, "hole at {n}");
            assert_eq!(alpha(n/2, 11*n/16), 0, "gap at {n}");
            let tip = |x| (0..n).find(|&y| alpha(x, y) >= 128).unwrap();
            assert_eq!(tip(n/8), tip(n-1-n/8), "level ends at {n}");
            assert!(alpha(n/2, 14*n/16) > 150, "runner at {n}");
            assert!((0..n).all(|i| alpha(i, 0) == 0 && alpha(i, n-1) == 0
                && alpha(0, i) == 0 && alpha(n-1, i) == 0), "clipped mark at {n}");
        }
    }

    #[test]
    fn rocker_upper_body_is_centred_over_the_runner_at_every_windows_size() {
        let look = Chosen::default().look_in(true);
        for dark in [true, false] {
            let colours = look.mark(Tool::Rocker, dark);
            for n in SIZES {
                let picture = icon(Tool::Rocker, &look, dark, n);
                // At the widest part of the bowl both edges land on whole pixels.
                let row = picture.rgba.chunks_exact(4 * n as usize).nth(n as usize / 4).unwrap();
                let mut ink = row.chunks_exact(4).enumerate().filter(|(_, p)| p[3] >= 128);
                assert_eq!(ink.next().unwrap().0, n as usize / 4, "stem at {n}px");
                assert_eq!(ink.next_back().unwrap().0 + 1, 3 * n as usize / 4, "bowl at {n}px");
                // The leg and the heavier stem give this outline a characteristic
                // centre of mass. Check it as well as the outer edges.
                for (&Rgb(r, g, b), expected) in colours.iter().zip([7.70, 8.0]) {
                    let mut weight = 0.;
                    let mut moment = 0.;
                    for (i, p) in picture.rgba.chunks_exact(4).enumerate() {
                        if p[..3] == [r, g, b] {
                            weight += p[3] as f64;
                            moment += (i as u32 % n) as f64 * p[3] as f64;
                        }
                    }
                    let centre = (moment / weight + 0.5) * 16. / n as f64;
                    assert!((centre - expected).abs() < 0.06, "expected {expected}, got {centre} at {n}px");
                }
            }
        }
    }

    #[test]
    fn every_icon_has_two_pieces_apart_at_every_size() {
        let look = Chosen::default().look_in(true);
        for tool in Tool::ALL {
            for size in SIZES {
                let places = [tool.shape().x, tool.shape().y].map(|e| places(e, size as f32));
                assert!(places.iter().all(|p| p.windows(2).all(|w| w[0].1 < w[1].1)), "{tool:?} at {size}: {places:?}");
                let [lit, body] = look.mark(tool, true);
                let picture = icon(tool, &look, true, size);
                let solid = |c: Rgb| picture.rgba.chunks_exact(4).filter(|p| p[3] == 255 && p[..3] == [c.0, c.1, c.2]).count();
                assert!(solid(lit) >= 4 && solid(body) >= 4, "{tool:?} at {size}: {} lit and {} body", solid(lit), solid(body));
                assert!(picture.rgba.chunks_exact(4).any(|p| p[3] == 0));
            }
        }
    }

    #[test]
    fn an_icon_file_has_every_size() {
        let file = icon_file(Tool::Search, &Chosen::default().look_in(true), true);
        assert_eq!(&file[..6], &[0, 0, 1, 0, SIZES.len() as u8, 0]);
        for (i, size) in SIZES.iter().enumerate() {
            let entry = &file[6 + 16 * i..][..16];
            let [len, at] = [8, 12].map(|i| u32::from_le_bytes(entry[i..i + 4].try_into().unwrap()) as usize);
            assert_eq!((entry[0] as u32, &file[at..at + 4]), (size % 256, &b"\x89PNG"[..]));
            assert!(at + len <= file.len());
        }
    }
}
