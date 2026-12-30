//! A picture in memory and the canvas it's put on. Paint.rs draws boxes and shapes on the same canvas. The app's Quick page
//! shares only this file (`app/src/open_apps.rs`), so it needs no drawing library for its icons.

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
    pub(super) fn put(&mut self, x: i32, y: i32, colour: u32, cover: u32) {
        if cover == 0 || x < 0 || y < 0 || x >= self.wide || y >= self.tall {
            return;
        }
        let at = (y * self.wide + x) as usize;
        self.px[at] = over(self.px[at], if cover >= 255 { colour } else { scale(colour, cover) });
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
}
