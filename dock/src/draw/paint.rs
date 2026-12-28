//! Pixels, by hand: round-cornered boxes, outlines, one soft shadow, pictures, and shapes. No graphics card and no toolkit.
//! A pixel is 0xAARRGGBB with its colour already multiplied by its alpha, which is what Windows wants for a see-through
//! window.

use zeno::{Cap, Fill, Format, Join, Mask, Stroke, Transform};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Colour {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Colour {
    pub const CLEAR: Colour = Colour { r: 0, g: 0, b: 0, a: 0 };
    pub const WHITE: Colour = Colour::hex(0xFFFFFF);
    pub const BLACK: Colour = Colour::hex(0x000000);

    pub const fn hex(n: u32) -> Colour {
        Colour { r: (n >> 16) as u8, g: (n >> 8) as u8, b: n as u8, a: 255 }
    }

    /// The same colour, this much there: 0.96 is nearly solid.
    pub fn at(self, part: f32) -> Colour {
        Colour { a: (self.a as f32 * part + 0.5) as u8, ..self }
    }

    fn pixel(self) -> u32 {
        let m = |v: u8| (v as u32 * self.a as u32 + 127) / 255;
        (self.a as u32) << 24 | m(self.r) << 16 | m(self.g) << 8 | m(self.b)
    }
}

/// A pixel times k, where 255 is all of it.
#[inline]
fn scale(c: u32, k: u32) -> u32 {
    let rb = (c & 0x00FF_00FF) * k + 0x0080_0080;
    let rb = ((rb + ((rb >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF;
    let ag = ((c >> 8) & 0x00FF_00FF) * k + 0x0080_0080;
    let ag = (ag + ((ag >> 8) & 0x00FF_00FF)) & 0xFF00_FF00;
    rb | ag
}

#[inline]
fn over(under: u32, top: u32) -> u32 {
    match top >> 24 {
        255 => top,
        0 if top == 0 => under,
        a => top.wrapping_add(scale(under, 255 - a)),
    }
}

/// A picture with its colour multiplied by its alpha: red, green, blue, alpha, as the shell gives an icon.
#[derive(Clone, PartialEq, Debug)]
pub struct Picture {
    pub wide: u32,
    pub tall: u32,
    pub pixels: Vec<u8>,
}

/// One of our own drawings, on a grid: a list of pieces, each filled or stroked in one colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroked {
    pub width: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub path: &'static str,
    pub colour: Colour,
    /// None fills it, leaving holes where the outline crosses itself.
    pub stroke: Option<Stroked>,
}

pub struct Canvas {
    pub wide: i32,
    pub tall: i32,
    pub px: Vec<u32>,
}

impl Canvas {
    pub fn new(wide: i32, tall: i32) -> Canvas {
        let (wide, tall) = (wide.max(1), tall.max(1));
        Canvas { wide, tall, px: vec![0; (wide * tall) as usize] }
    }

    #[inline]
    fn put(&mut self, x: i32, y: i32, colour: u32, cover: u32) {
        if cover == 0 || x < 0 || y < 0 || x >= self.wide || y >= self.tall {
            return;
        }
        let at = (y * self.wide + x) as usize;
        self.px[at] = over(self.px[at], if cover >= 255 { colour } else { scale(colour, cover) });
    }

    /// A box with round corners. Sizes may fall between pixels, and its edge is smoothed.
    pub fn round(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, colour: Colour) {
        self.ring_or_fill(x, y, w, h, r, None, colour);
    }

    /// Only its outline, this wide, inside the box.
    pub fn ring(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, colour: Colour) {
        self.ring_or_fill(x, y, w, h, r, Some(width), colour);
    }

    fn ring_or_fill(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, ring: Option<f32>, colour: Colour) {
        let c = colour.pixel();
        if c >> 24 == 0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let r = r.min(w / 2.0).min(h / 2.0);
        for py in (y.floor() as i32).max(0)..(y + h).ceil().min(self.tall as f32) as i32 {
            for px in (x.floor() as i32).max(0)..(x + w).ceil().min(self.wide as f32) as i32 {
                let at = (px as f32 + 0.5, py as f32 + 0.5);
                let mut cover = inside(at, x, y, w, h, r);
                if let Some(t) = ring {
                    cover -= inside(at, x + t, y + t, w - 2.0 * t, h - 2.0 * t, (r - t).max(0.0));
                }
                self.put(px, py, c, (cover.clamp(0.0, 1.0) * 255.0 + 0.5) as u32);
            }
        }
    }

    /// A plain box on whole pixels.
    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, colour: Colour) {
        let c = colour.pixel();
        for py in y..y + h {
            for px in x..x + w {
                self.put(px, py, c, 255);
            }
        }
    }

    /// One byte a pixel saying how much of it is covered, in one colour: letters and our icons.
    pub fn cover(&mut self, mask: &[u8], wide: i32, tall: i32, x: i32, y: i32, colour: Colour) {
        let c = colour.pixel();
        for row in 0..tall {
            for col in 0..wide {
                self.put(x + col, y + row, c, mask[(row * wide + col) as usize] as u32);
            }
        }
    }

    /// A picture at its own size.
    pub fn picture(&mut self, p: &Picture, x: i32, y: i32) {
        for row in 0..p.tall as i32 {
            for col in 0..p.wide as i32 {
                let s = &p.pixels[((row * p.wide as i32 + col) * 4) as usize..][..4];
                self.put(x + col, y + row, (s[3] as u32) << 24 | (s[0] as u32) << 16 | (s[1] as u32) << 8 | s[2] as u32, 255);
            }
        }
    }

    /// A picture fitted into a box of another size, each new pixel the average of what it covers.
    pub fn picture_fit(&mut self, p: &Picture, x: f32, y: f32, w: f32, h: f32) {
        if (w - p.wide as f32).abs() < 0.01 && (h - p.tall as f32).abs() < 0.01 && x.fract() == 0.0 && y.fract() == 0.0 {
            return self.picture(p, x as i32, y as i32);
        }
        let (sx, sy) = (p.wide as f32 / w, p.tall as f32 / h);
        for py in y.floor() as i32..(y + h).ceil() as i32 {
            for px in x.floor() as i32..(x + w).ceil() as i32 {
                // The part of the picture this pixel covers.
                let (u0, u1) = (((px as f32 - x) * sx).max(0.0), ((px as f32 + 1.0 - x) * sx).min(p.wide as f32));
                let (v0, v1) = (((py as f32 - y) * sy).max(0.0), ((py as f32 + 1.0 - y) * sy).min(p.tall as f32));
                if u1 <= u0 || v1 <= v0 {
                    continue;
                }
                let (mut sum, mut all) = ([0.0f32; 4], 0.0f32);
                for v in v0.floor() as i32..v1.ceil() as i32 {
                    let hy = (v1.min(v as f32 + 1.0) - v0.max(v as f32)).max(0.0);
                    for u in u0.floor() as i32..u1.ceil() as i32 {
                        let part = (u1.min(u as f32 + 1.0) - u0.max(u as f32)).max(0.0) * hy;
                        let s = &p.pixels[((v * p.wide as i32 + u) * 4) as usize..][..4];
                        (0..4).for_each(|i| sum[i] += s[i] as f32 * part);
                        all += part;
                    }
                }
                // Less than a whole pixel at the box's edge counts for less.
                let k = 1.0 / (sx * sy);
                let v = sum.map(|s| (s * k + 0.5).min(255.0) as u32);
                let _ = all;
                self.put(px, py, v[3] << 24 | v[0] << 16 | v[1] << 8 | v[2], 255);
            }
        }
    }

    /// One of our own drawings, made on a grid `grid` units across, drawn `size` pixels across with its corner at x, y.
    /// `fill` is how much of that box the drawing takes, kept in the middle, as the mockup's icons are.
    pub fn shape(&mut self, parts: &[Part], grid: f32, x: f32, y: f32, size: f32, fill: f32) {
        let k = size * fill / grid;
        let edge = size * (1.0 - fill) / 2.0;
        let (ox, oy) = (x.floor(), y.floor());
        let n = (size.ceil() as i32 + 2).max(1);
        let mut mask = vec![0u8; (n * n) as usize];
        for part in parts {
            mask.fill(0);
            let place = Transform::scale(k, k).then_translate(x - ox + edge, y - oy + edge);
            let mut line = Stroke::new(part.stroke.map_or(1.0, |s| s.width));
            line.cap(Cap::Round).join(Join::Round);
            let mut m = Mask::new(part.path);
            m.size(n as u32, n as u32).format(Format::Alpha).transform(Some(place));
            match part.stroke {
                Some(_) => m.style(&line),
                None => m.style(Fill::EvenOdd),
            };
            m.render_into(&mut mask, None);
            self.cover(&mask, n, n, ox as i32, oy as i32, part.colour);
        }
    }

    /// Wipe a box back to nothing, so what's under the window shows.
    pub fn clear(&mut self, x: i32, y: i32, w: i32, h: i32) {
        for py in y.max(0)..(y + h).min(self.tall) {
            for px in x.max(0)..(x + w).min(self.wide) {
                self.px[(py * self.wide + px) as usize] = 0;
            }
        }
    }

    /// Make sure a press lands here: one part in 255 of black, which nobody can see. Windows lets a press through a
    /// window wherever it's fully clear.
    pub fn catch_presses(&mut self, x: i32, y: i32, w: i32, h: i32) {
        for py in y.max(0)..(y + h).min(self.tall) {
            for px in x.max(0)..(x + w).min(self.wide) {
                let p = &mut self.px[(py * self.wide + px) as usize];
                if *p >> 24 == 0 {
                    *p = 0x0100_0000;
                }
            }
        }
    }
}

/// How much of the pixel centred here is inside a round-cornered box, from 0 to 1.
fn inside(at: (f32, f32), x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    let (qx, qy) = ((at.0 - x - w / 2.0).abs() - (w / 2.0 - r), (at.1 - y - h / 2.0).abs() - (h / 2.0 - r));
    let far = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
    (0.5 - far).clamp(0.0, 1.0)
}

/// The soft shadow of a round-cornered box, as a web page draws one: the box blurred, moved down, and cut away where
/// the box itself is. `blur` is the web's number, which is twice the spread.
pub struct Shadow {
    pub wide: i32,
    pub tall: i32,
    /// How far the picture reaches past the box on the left and top.
    pub left: i32,
    pub top: i32,
    pub cover: Vec<u8>,
}

pub fn shadow(w: f32, h: f32, r: f32, blur: f32, down: f32) -> Shadow {
    let reach = (blur * 1.5).ceil() as i32;
    let (wide, tall) = (w.ceil() as i32 + 2 * reach, h.ceil() as i32 + 2 * reach + down.ceil() as i32);
    let mut a = vec![0f32; (wide * tall) as usize];
    for y in 0..tall {
        for x in 0..wide {
            a[(y * wide + x) as usize] = inside((x as f32 + 0.5, y as f32 + 0.5), reach as f32, reach as f32 + down, w, h, r);
        }
    }
    let mut b = vec![0f32; a.len()];
    // Three passes of a plain average are within a few parts in a hundred of a true blur, and need no table.
    for size in boxes(blur / 2.0) {
        slide(&a, &mut b, wide as usize, tall as usize, size, false);
        slide(&b, &mut a, wide as usize, tall as usize, size, true);
    }
    let cover = (0..a.len())
        .map(|i| {
            let (x, y) = ((i as i32 % wide) as f32 + 0.5, (i as i32 / wide) as f32 + 0.5);
            let cut = 1.0 - inside((x, y), reach as f32, reach as f32, w, h, r);
            (a[i] * cut * 255.0 + 0.5) as u8
        })
        .collect();
    Shadow { wide, tall, left: reach, top: reach, cover }
}

/// Three box widths, each odd, that together blur as much as this spread.
fn boxes(spread: f32) -> [usize; 3] {
    let ideal = (12.0 * spread * spread / 3.0 + 1.0).sqrt();
    let mut low = ideal.floor() as usize;
    if low % 2 == 0 {
        low -= 1;
    }
    let low = low.max(1);
    let lows = ((12.0 * spread * spread - (3 * low * low + 12 * low + 9) as f32) / (-4.0 * low as f32 - 4.0)).round() as usize;
    std::array::from_fn(|i| if i < lows { low } else { low + 2 })
}

fn slide(from: &[f32], to: &mut [f32], wide: usize, tall: usize, size: usize, down: bool) {
    let half = (size / 2) as isize;
    let (lines, long, step, next) = if down { (wide, tall, wide, 1) } else { (tall, wide, 1, wide) };
    for line in 0..lines {
        let at = |i: isize| if i < 0 || i >= long as isize { 0.0 } else { from[line * next + i as usize * step] };
        let mut sum: f32 = (-half..=half).map(at).sum();
        for i in 0..long as isize {
            to[line * next + i as usize * step] = sum / size as f32;
            sum += at(i + half + 1) - at(i - half);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_round_box_is_solid_inside_and_clear_at_its_corners() {
        let mut c = Canvas::new(40, 40);
        c.round(0.0, 0.0, 40.0, 40.0, 18.0, Colour::hex(0x102030));
        assert_eq!(c.px[20 * 40 + 20], 0xFF10_2030);
        assert_eq!(c.px[0], 0, "the very corner is outside the curve");
        // On the top row the curve of an 18 round corner crosses the 14th pixel.
        let edge = c.px[13] >> 24;
        assert!(edge > 0 && edge < 255, "the curve's edge is smoothed, and was {edge}");
    }

    #[test]
    fn see_through_colour_is_multiplied() {
        let mut c = Canvas::new(2, 1);
        c.fill(0, 0, 2, 1, Colour::hex(0xFF0000).at(0.5));
        assert_eq!(c.px[0] >> 24, 128);
        assert_eq!((c.px[0] >> 16) & 255, 128, "red is halved with it");
        c.fill(0, 0, 1, 1, Colour::hex(0x00FF00));
        assert_eq!(c.px[0], 0xFF00_FF00, "a solid colour covers what was there");
    }

    #[test]
    fn an_outline_leaves_the_middle_alone() {
        let mut c = Canvas::new(20, 20);
        c.ring(0.0, 0.0, 20.0, 20.0, 4.0, 2.0, Colour::WHITE);
        assert_eq!(c.px[10 * 20 + 10], 0);
        assert_eq!(c.px[10 * 20], 0xFFFF_FFFF);
        assert_eq!(c.px[10 * 20 + 1], 0xFFFF_FFFF);
        assert_eq!(c.px[10 * 20 + 2], 0);
    }

    #[test]
    fn the_shadow_is_darkest_under_the_box_and_gone_at_its_edge() {
        let s = shadow(100.0, 40.0, 10.0, 34.0, 12.0);
        let at = |x: i32, y: i32| s.cover[(y * s.wide + x) as usize];
        assert_eq!(at(s.left + 50, s.top + 20), 0, "nothing shows through the box itself");
        let below = at(s.left + 50, s.top + 41);
        assert!(below > 100, "just under the box it's strong, and was {below}");
        assert!(at(0, 0) < 3 && at(s.wide - 1, s.tall - 1) < 3, "and it fades to nothing");
        assert!(at(s.left + 50, s.top + 60) < below, "it fades going down");
    }

    #[test]
    fn a_picture_made_smaller_keeps_its_colour() {
        let p = Picture { wide: 4, tall: 4, pixels: [10, 20, 30, 255].repeat(16) };
        let mut c = Canvas::new(2, 2);
        c.picture_fit(&p, 0.0, 0.0, 2.0, 2.0);
        assert_eq!(c.px[0], 0xFF0A_141E);
        assert_eq!(c.px[3], 0xFF0A_141E);
    }

    #[test]
    fn a_shape_is_drawn_where_it_is_put() {
        let mut c = Canvas::new(16, 16);
        let square = [Part { path: "M4 4H12V12H4Z", colour: Colour::WHITE, stroke: None }];
        c.shape(&square, 16.0, 0.0, 0.0, 16.0, 1.0);
        assert_eq!(c.px[8 * 16 + 8], 0xFFFF_FFFF);
        assert_eq!(c.px[2 * 16 + 2], 0);
    }

    #[test]
    fn a_clear_strip_can_still_take_a_press() {
        let mut c = Canvas::new(3, 1);
        c.fill(0, 0, 1, 1, Colour::WHITE);
        c.catch_presses(0, 0, 3, 1);
        assert_eq!(c.px, [0xFFFF_FFFF, 0x0100_0000, 0x0100_0000]);
    }
}
