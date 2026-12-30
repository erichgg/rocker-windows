//! Every drawing call the dock makes goes through here, so how it's drawn can be swapped without touching anything
//! else. The dock says what to draw as a list of `Op`s in whole-window pixels, and this turns the list into a picture
//! and hands the picture to a window.
//!
//! Decision: drawn by hand, in software, with no toolkit. The measurements that decided it are at the top of
//! dock/DOCK-RECEIPT.md. To draw with a toolkit instead, replace `render`, `Words`, and `Glass`, and keep `Op`.

mod glass;
mod paint;
mod picture;
mod text;

use std::sync::Arc;

pub use glass::{Glass, Proc, register};
pub use paint::{Colour, Part, Shadow, Stroked, shadow};
pub use picture::{Canvas, Picture};
pub use text::{Measure, Words};

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// A filled box with round corners.
    Round { x: f32, y: f32, w: f32, h: f32, r: f32, colour: Colour },
    /// Only the outline of one, this wide, inside it.
    Ring { x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, colour: Colour },
    /// A real app's own icon, fitted into a box and otherwise untouched.
    Picture { picture: Arc<Picture>, x: f32, y: f32, w: f32, h: f32 },
    /// One of our own drawings. `crossed` puts a line through it, for a muted mic.
    Mark { parts: Vec<Part>, grid: f32, x: f32, y: f32, size: f32, fill: f32, crossed: Option<Colour> },
    /// One line of words, starting at x with its baseline at `base`.
    Words { text: String, x: f32, base: f32, px: f32, bold: bool, colour: Colour },
    /// A strip that takes presses though nothing shows in it.
    Catch { x: i32, y: i32, w: i32, h: i32 },
}

/// The picture for one window.
pub fn render(ops: &[Op], wide: i32, tall: i32, words: &Words) -> Canvas {
    let mut c = Canvas::new(wide, tall);
    for op in ops {
        match op {
            Op::Round { x, y, w, h, r, colour } => c.round(*x, *y, *w, *h, *r, *colour),
            Op::Ring { x, y, w, h, r, width, colour } => c.ring(*x, *y, *w, *h, *r, *width, *colour),
            Op::Picture { picture, x, y, w, h } => c.picture_fit(picture, *x, *y, *w, *h),
            Op::Mark { parts, grid, x, y, size, fill, crossed } => match crossed {
                None => c.shape(parts, *grid, *x, *y, *size, *fill),
                Some(line) => crossed_out(&mut c, parts, *grid, *x, *y, *size, *fill, *line),
            },
            Op::Words { text, x, base, px, bold, colour } => {
                words.draw(&mut c, text, *x, *base, *px, *bold, *colour);
            }
            Op::Catch { x, y, w, h } => c.catch_presses(*x, *y, *w, *h),
        }
    }
    c
}

/// A mark with a line through it and a gap either side of the line, as the mockup's muted mic has.
#[allow(clippy::too_many_arguments)]
fn crossed_out(c: &mut Canvas, parts: &[Part], grid: f32, x: f32, y: f32, size: f32, fill: f32, line: Colour) {
    let n = size.ceil() as i32 + 2;
    let (ox, oy) = (x.floor(), y.floor());
    let mut own = Canvas::new(n, n);
    own.shape(parts, grid, x - ox, y - oy, size, fill);
    let mut gap = Canvas::new(n, n);
    let band = [Part { path: "M0 0L16 16", colour: Colour::WHITE, stroke: Some(Stroked { width: 4.6 * grid / 16.0 }) }];
    gap.shape(&band, 16.0, x - ox, y - oy, size, fill);
    for (p, g) in own.px.iter_mut().zip(&gap.px) {
        let keep = 255 - (g >> 24);
        let part = |v: u32| (v * keep + 127) / 255;
        *p = part(*p >> 24) << 24 | part((*p >> 16) & 255) << 16 | part((*p >> 8) & 255) << 8 | part(*p & 255);
    }
    let stroke = [Part { path: "M1.5 1.5L14.5 14.5", colour: line, stroke: Some(Stroked { width: 1.8 }) }];
    own.shape(&stroke, 16.0, x - ox, y - oy, size, fill);
    let as_picture = Picture { wide: n as u32, tall: n as u32, pixels: own.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]).collect() };
    c.picture(&as_picture, ox as i32, oy as i32);
}

/// The picture as a file anyone can open: 32 bits a pixel with its alpha, top row first.
pub fn bmp(c: &Canvas) -> Vec<u8> {
    let (data, head) = (c.px.len() as u32 * 4, 14 + 108u32);
    let mut out = Vec::with_capacity((head + data) as usize);
    out.extend(b"BM");
    out.extend((head + data).to_le_bytes());
    out.extend([0u8; 4]);
    out.extend(head.to_le_bytes());
    // BITMAPV4HEADER, which is the one that says where the alpha is.
    out.extend(108u32.to_le_bytes());
    out.extend(c.wide.to_le_bytes());
    out.extend((-c.tall).to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(32u16.to_le_bytes());
    out.extend(3u32.to_le_bytes());
    out.extend(data.to_le_bytes());
    out.extend([0u8; 16]);
    for mask in [0x00FF_0000u32, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000] {
        out.extend(mask.to_le_bytes());
    }
    out.extend(b"BGRs");
    out.extend([0u8; 48]);
    for p in &c.px {
        out.extend(p.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_as_long_as_it_says() {
        let c = Canvas::new(3, 2);
        let file = bmp(&c);
        assert_eq!(file.len(), 14 + 108 + 3 * 2 * 4);
        assert_eq!(u32::from_le_bytes(file[2..6].try_into().unwrap()) as usize, file.len());
        assert_eq!(u32::from_le_bytes(file[10..14].try_into().unwrap()), 122, "where the pixels start");
    }
}
