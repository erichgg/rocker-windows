//! Pictures: from the way Windows copies them to PNG and back, and the small one shown beside the list.

use std::io::Cursor;

/// The small one is never bigger than this on either side. It fills the space beside the list on a 4K screen.
const SMALL: usize = 960;
/// The picture on a card, which is this big in the wide layout.
const CARD: usize = 432;

/// Four numbers for each dot: red, green, blue, and how solid it is.
pub struct Picture {
    pub wide: u32,
    pub tall: u32,
    pub dots: Vec<u8>,
}

fn at<const N: usize>(b: &[u8], i: usize) -> Option<[u8; N]> {
    b.get(i..i + N)?.try_into().ok()
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    at(b, i).map(u32::from_le_bytes)
}

/// Read what Windows calls a DIB. Every size in it is checked, because any program can put anything there.
pub fn from_dib(b: &[u8]) -> Option<Picture> {
    let head = u32_at(b, 0)? as usize;
    if !(40..=b.len()).contains(&head) {
        return None;
    }
    let (wide, tall) = (u32_at(b, 4)? as i32, u32_at(b, 8)? as i32);
    let (bits, kind, used) = (u16::from_le_bytes(at(b, 14)?) as usize, u32_at(b, 16)?, u32_at(b, 32)? as usize);
    let (w, h, down) = (usize::try_from(wide).ok()?, tall.unsigned_abs() as usize, tall > 0);
    if w == 0 || h == 0 || w > 65_535 || h > 65_535 || !matches!(kind, 0 | 3 | 6) {
        return None;
    }
    let mut start = head;
    let masks = if kind == 0 {
        match bits {
            16 => [0x7C00, 0x3E0, 0x1F, 0],
            _ => [0xFF_0000, 0xFF00, 0xFF, 0xFF00_0000],
        }
    } else {
        // They're in the longer headers, and after the short one.
        if head == 40 {
            start += if kind == 6 { 16 } else { 12 };
        }
        [u32_at(b, 40)?, u32_at(b, 44)?, u32_at(b, 48)?, if head >= 56 || kind == 6 { u32_at(b, 52)? } else { 0 }]
    };
    let colours = if bits <= 8 { if used == 0 { 1 << bits } else { used.min(256) } } else { used.min(256) };
    let table = b.get(start..start + colours * 4)?;
    start += colours * 4;
    let line = (w * bits).div_ceil(32) * 4;
    let body = b.get(start..start.checked_add(line.checked_mul(h)?)?)?;

    let part = |dot: u32, mask: u32| -> u8 {
        if mask == 0 {
            return 0;
        }
        let (value, most) = ((dot & mask) >> mask.trailing_zeros(), mask >> mask.trailing_zeros());
        (value as u64 * 255 / most as u64) as u8
    };
    let plain = masks[..3] == [0xFF_0000, 0xFF00, 0xFF];
    let mut dots = Vec::with_capacity(w.checked_mul(h)?.checked_mul(4)?);
    let mut solid = false;
    for y in 0..h {
        let row = &body[if down { h - 1 - y } else { y } * line..][..line];
        match bits {
            1 | 4 | 8 => {
                for x in 0..w {
                    let i = (row[x * bits / 8] >> (8 - bits - x * bits % 8)) as usize & ((1 << bits) - 1);
                    let c = table.get(i * 4..i * 4 + 3).unwrap_or(&[0, 0, 0]);
                    dots.extend([c[2], c[1], c[0], 255]);
                }
            }
            16 => {
                for d in row.chunks_exact(2).take(w) {
                    let d = u16::from_le_bytes([d[0], d[1]]) as u32;
                    dots.extend([part(d, masks[0]), part(d, masks[1]), part(d, masks[2]), 255]);
                }
            }
            24 => row.chunks_exact(3).take(w).for_each(|d| dots.extend([d[2], d[1], d[0], 255])),
            32 if plain => {
                for d in row.chunks_exact(4).take(w) {
                    solid |= d[3] != 0;
                    dots.extend([d[2], d[1], d[0], d[3]]);
                }
            }
            32 => {
                for d in row.chunks_exact(4).take(w) {
                    let d = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
                    let a = part(d, masks[3]);
                    solid |= a != 0;
                    dots.extend([part(d, masks[0]), part(d, masks[1]), part(d, masks[2]), a]);
                }
            }
            _ => return None,
        }
    }
    // Most programs leave the fourth number at 0 without meaning see-through.
    if bits == 32 && !solid {
        dots.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
    }
    Some(Picture { wide: w as u32, tall: h as u32, dots })
}

/// The kind with a header that says how solid each dot is, which Windows makes the older kinds from.
pub fn to_dib(p: &Picture) -> Vec<u8> {
    let mut b = Vec::with_capacity(124 + p.dots.len());
    b.extend(124u32.to_le_bytes());
    b.extend((p.wide as i32).to_le_bytes());
    b.extend((p.tall as i32).to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(32u16.to_le_bytes());
    b.extend(3u32.to_le_bytes());
    b.extend((p.dots.len() as u32).to_le_bytes());
    b.extend([0; 16]);
    for mask in [0xFF_0000u32, 0xFF00, 0xFF, 0xFF00_0000] {
        b.extend(mask.to_le_bytes());
    }
    b.extend(0x7352_4742u32.to_le_bytes()); // sRGB
    b.resize(124, 0);
    b[108..112].copy_from_slice(&4u32.to_le_bytes()); // for pictures
    let line = p.wide as usize * 4;
    for row in p.dots.chunks_exact(line).rev() {
        row.chunks_exact(4).for_each(|d| b.extend([d[2], d[1], d[0], d[3]]));
    }
    b
}

/// How big a PNG is, without reading the picture in it.
pub fn size_of_png(bytes: &[u8]) -> Option<(u32, u32)> {
    let r = png::Decoder::new(Cursor::new(bytes)).read_info().ok()?;
    Some((r.info().width, r.info().height))
}

pub fn from_png(bytes: &[u8]) -> Option<Picture> {
    let mut d = png::Decoder::new_with_limits(Cursor::new(bytes), png::Limits { bytes: crate::board::MOST * 2 });
    d.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut r = d.read_info().ok()?;
    let mut dots = vec![0; r.output_buffer_size().filter(|n| *n <= crate::board::MOST * 2)?];
    let made = r.next_frame(&mut dots).ok()?;
    dots.truncate(made.buffer_size());
    if made.color_type == png::ColorType::GrayscaleAlpha {
        dots = dots.chunks_exact(2).flat_map(|d| [d[0], d[0], d[0], d[1]]).collect();
    }
    (dots.len() == made.width as usize * made.height as usize * 4).then_some(Picture { wide: made.width, tall: made.height, dots })
}

/// Quick rather than smallest: a 4K screen takes a moment, not seconds.
pub fn to_png(p: &Picture) -> Option<Vec<u8>> {
    let solid = p.dots.iter().skip(3).step_by(4).all(|a| *a == 255);
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, p.wide, p.tall);
    e.set_color(if solid { png::ColorType::Rgb } else { png::ColorType::Rgba });
    e.set_compression(png::Compression::Fast);
    let mut w = e.write_header().ok()?;
    if solid {
        let rgb: Vec<u8> = p.dots.chunks_exact(4).flat_map(|d| [d[0], d[1], d[2]]).collect();
        w.write_image_data(&rgb).ok()?;
    } else {
        w.write_image_data(&p.dots).ok()?;
    }
    w.finish().ok()?;
    Some(out)
}

/// Each dot of the small one is the average of the dots it stands for.
pub fn small(p: &Picture) -> Picture {
    shrink(p, SMALL)
}

/// The middle of it, as a square for a card.
pub fn card(p: &Picture) -> Picture {
    let (w, h) = (p.wide as usize, p.tall as usize);
    let side = w.min(h);
    let (x, y) = ((w - side) / 2, (h - side) / 2);
    let dots = (y..y + side).flat_map(|row| p.dots[(row * w + x) * 4..(row * w + x + side) * 4].iter().copied()).collect();
    shrink(&Picture { wide: side as u32, tall: side as u32, dots }, CARD)
}

fn shrink(p: &Picture, most: usize) -> Picture {
    let (w, h) = (p.wide as usize, p.tall as usize);
    let by = (w.max(h) as f32 / most as f32).max(1.0);
    let (nw, nh) = (((w as f32 / by).round() as usize).max(1), ((h as f32 / by).round() as usize).max(1));
    let mut dots = Vec::with_capacity(nw * nh * 4);
    for y in 0..nh {
        let (y0, y1) = (y * h / nh, ((y + 1) * h / nh).max(y * h / nh + 1));
        for x in 0..nw {
            let (x0, x1) = (x * w / nw, ((x + 1) * w / nw).max(x * w / nw + 1));
            let (mut sum, mut weight) = ([0u32; 3], 0u32);
            for row in y0..y1 {
                for d in p.dots[(row * w + x0) * 4..(row * w + x1) * 4].chunks_exact(4) {
                    (0..3).for_each(|c| sum[c] += d[c] as u32 * d[3] as u32);
                    weight += d[3] as u32;
                }
            }
            let dot = sum.map(|s| s.checked_div(weight).unwrap_or(0) as u8);
            dots.extend([dot[0], dot[1], dot[2], (weight / ((y1 - y0) * (x1 - x0)) as u32) as u8]);
        }
    }
    Picture { wide: nw as u32, tall: nh as u32, dots }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(w: u32, h: u32, solid: bool) -> Picture {
        let dots = (0..w * h).flat_map(|i| [(i % 251) as u8, (i / w) as u8, 7, if solid || i % 3 > 0 { 255 } else { 40 }]).collect();
        Picture { wide: w, tall: h, dots }
    }

    #[test]
    fn there_and_back_without_a_change() {
        for solid in [true, false] {
            let p = made(37, 23, solid);
            let dib = to_dib(&p);
            let back = from_dib(&dib).unwrap();
            assert_eq!((back.wide, back.tall, &back.dots), (37, 23, &p.dots));
            let png = to_png(&back).unwrap();
            assert_eq!(size_of_png(&png), Some((37, 23)));
            assert_eq!(from_png(&png).unwrap().dots, p.dots);
        }
    }

    #[test]
    fn the_older_kinds_and_broken_ones() {
        let head = |w: i32, h: i32, bits: u16, kind: u32| {
            let mut b = 40u32.to_le_bytes().to_vec();
            b.extend(w.to_le_bytes());
            b.extend(h.to_le_bytes());
            b.extend(1u16.to_le_bytes());
            b.extend(bits.to_le_bytes());
            b.extend(kind.to_le_bytes());
            b.resize(40, 0);
            b
        };
        // Two by two, 24 bits, bottom row first, each row filled up to 8.
        let mut b = head(2, 2, 24, 0);
        b.extend([1, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12, 0, 0]);
        assert_eq!(from_dib(&b).unwrap().dots, [9, 8, 7, 255, 12, 11, 10, 255, 3, 2, 1, 255, 6, 5, 4, 255]);
        // One bit with two colours, top row first.
        let mut b = head(3, -1, 1, 0);
        b.extend([0, 0, 0, 0, 255, 255, 255, 0, 0b1010_0000, 0, 0, 0]);
        assert_eq!(from_dib(&b).unwrap().dots, [255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255]);
        // 32 bits with nothing in the fourth number isn't see-through, and it can bring its own order.
        let mut b = head(1, 1, 32, 3);
        [0xFFu32, 0xFF00, 0xFF_0000].iter().for_each(|m| b.extend(m.to_le_bytes()));
        b.extend([1, 2, 3, 0]);
        assert_eq!(from_dib(&b).unwrap().dots, [1, 2, 3, 255]);
        let mut b = head(1, 1, 16, 0);
        b.extend([0xFF, 0x7F, 0, 0]);
        assert_eq!(from_dib(&b).unwrap().dots, [255, 255, 255, 255]);

        for bad in [head(i32::MAX, i32::MAX, 32, 0), head(-5, 5, 32, 0), head(5, i32::MIN, 24, 0), head(5, 5, 31, 0), head(5, 5, 32, 4), vec![40, 0], vec![]] {
            assert!(from_dib(&bad).is_none());
        }
        let good = to_dib(&made(9, 9, true));
        for cut in 0..good.len() {
            assert!(from_dib(&good[..cut]).is_none());
        }
        assert!(from_png(b"not a picture").is_none());
    }

    #[test]
    fn a_small_one_keeps_its_shape() {
        let s = small(&made(3840, 2160, true));
        assert_eq!((s.wide, s.tall, s.dots.len()), (960, 540, 960 * 540 * 4));
        let s = small(&made(5, 4000, true));
        assert_eq!((s.wide, s.tall), (1, 960));
        let s = small(&made(20, 10, true));
        assert_eq!((s.wide, s.tall), (20, 10));
    }
}
