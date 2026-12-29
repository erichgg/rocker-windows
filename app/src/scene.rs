//! The picture of the desk, painted in the colours the lights are really showing.
//!
//! ui/desk.png is the desk with everything off. Each ui/light-*.png says how much of a pixel is that
//! device's light, and each ui/gone-*.png how it changes when that device is unplugged. Painting is one
//! pass over the lit pixels, done only when a light or the size changes, so an idle window costs nothing.
//! ui/make_art.mjs makes the layers from the approved drawing.

use desk_control::keys::{Key, keys};
use desk_control::look::{Colour, Effect, Light, LightId};
use slint::{Image, Rgb8Pixel, SharedPixelBuffer};

/// What a picture shows, in millimetres. ui/make_art.mjs has the same numbers.
pub struct View {
    left: f32,
    top: f32,
    pub wide: f32,
    /// The place that sits in the middle of the window, whatever its shape.
    middle: (f32, f32),
    /// Where the keyboard's corner is, and how big one of its millimetres is.
    keyboard: (f32, f32, f32),
    /// Where the lights on the board's strips start, and how far apart they are.
    strip: (f32, f32),
    desk: &'static [u8],
    lights: &'static [(LightId, &'static [u8])],
    /// It has a picture of each device unplugged.
    fades: bool,
}

pub static DESK: View = View {
    left: 0.0,
    top: -137.13,
    wide: 1322.0,
    middle: (661.0, 213.0),
    keyboard: (66.0, 118.0, 1.0),
    strip: (57.0, 293.0 / 20.0),
    desk: include_bytes!("../ui/desk.png"),
    lights: &[
        (LightId::Mousemat, include_bytes!("../ui/light-mat.png")),
        (LightId::Keyboard, include_bytes!("../ui/light-kb.png")),
        (LightId::Board, include_bytes!("../ui/light-board.png")),
    ],
    fades: true,
};
/// The keyboard up close.
pub static KEYS: View = View {
    left: -61.0,
    top: 81.0,
    wide: 720.0,
    middle: (299.0, 206.0),
    keyboard: (66.0, 118.0, 1.0),
    strip: (57.0, 293.0 / 20.0),
    desk: include_bytes!("../ui/keys.png"),
    lights: &[(LightId::Mousemat, include_bytes!("../ui/keys-light-mat.png")), (LightId::Keyboard, include_bytes!("../ui/keys-light-kb.png"))],
    fades: false,
};
/// The wide layout's desk, from straight above, with the PC's parts laid out on it. Its sizes are the drawing's own, not
/// millimetres. The parts are this PC's, so it's only in the private build. The two screens on it are ui/private-flat.slint's.
#[cfg(feature = "jobs")]
pub static FLAT: View = View {
    left: 0.0,
    top: 0.0,
    wide: 1492.0,
    middle: (746.0, 360.0),
    keyboard: (53.04, 547.6, 0.7458),
    strip: (20.4, 21.2),
    desk: include_bytes!("../ui/private-flat-desk.png"),
    lights: &[
        (LightId::Mousemat, include_bytes!("../ui/private-flat-light-mat.png")),
        (LightId::Keyboard, include_bytes!("../ui/private-flat-light-kb.png")),
        (LightId::Board, include_bytes!("../ui/private-flat-light-board.png")),
        (LightId::Ram, include_bytes!("../ui/private-flat-light-mem.png")),
    ],
    fades: false,
};

/// How wide the keyboard is.
const KEYBOARD: f32 = 466.0;

/// What every device is doing. Lights are in LightId order, and None paints that one dark.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Showing {
    pub lights: [Option<Light>; 4],
    /// Keyboard, mousemat, board, and mouse.
    pub gone: [bool; 4],
}

/// The part of a picture that isn't empty.
struct Layer {
    x: usize,
    y: usize,
    w: usize,
    px: Vec<u8>,
}

pub struct Scene {
    view: &'static View,
    w: usize,
    h: usize,
    /// Three bytes a pixel, with whatever is unplugged already faded.
    desk: Vec<u8>,
    gone: [bool; 4],
    lights: Vec<(LightId, Layer)>,
    /// Which key each pixel of the keyboard's layer belongs to. Only made for an effect that needs it.
    keys: Vec<u8>,
}

/// A number from 0 to 1 that looks random and is always the same for the same key.
fn chance(i: usize) -> f32 {
    ((i as f64 * 12.9898).sin() * 43758.5453).rem_euclid(1.0) as f32
}

/// What each key shows in an effect where they aren't all alike.
fn each_key(effect: &Effect, plain: Colour) -> Vec<(Colour, f32)> {
    let one = |(i, k): (usize, &Key)| match effect {
        Effect::Painted(p) => p.get(i).map_or((plain, 0.0), |c| (c, 1.0)),
        Effect::Wave(..) => (hsl(k.x / KEYBOARD * 300.0, 0.95, 0.58), 1.0),
        Effect::Wheel(..) => (hsl((k.y - 78.0).atan2((k.x - 220.0) / 2.0).to_degrees() + 200.0, 0.95, 0.58), 1.0),
        Effect::Starlight(cs, _) => {
            let colour = match cs[..] {
                [] => hsl(chance(i + 40) * 360.0, 0.95, 0.6),
                [_, b] if chance(i + 9) <= 0.5 => b,
                _ => plain,
            };
            (colour, (0.5 + 0.75 * (chance(i) * 6.3).cos()).clamp(0.0, 1.0))
        }
        _ => (plain, if k.y > 30.0 { pressed(k.name) } else { 0.0 }),
    };
    keys().iter().enumerate().map(one).collect()
}

/// How bright a key is a moment after G was pressed.
fn pressed(label: &str) -> f32 {
    match label {
        "G" => 1.0,
        "H" => 0.8,
        "T" => 0.5,
        "Y" | "B" => 0.45,
        "F" | "N" => 0.4,
        "J" => 0.35,
        "V" => 0.25,
        "R" | "U" => 0.2,
        _ => 0.0,
    }
}

fn decode(png: &[u8]) -> (usize, usize, usize, Vec<u8>) {
    let mut d = png::Decoder::new(std::io::Cursor::new(png));
    d.set_transformations(png::Transformations::EXPAND);
    let mut r = d.read_info().expect("the drawing is part of the program");
    let mut buf = vec![0; r.output_buffer_size().expect("the drawing has a sensible size")];
    let info = r.next_frame(&mut buf).expect("the drawing is part of the program");
    let channels = info.color_type.samples();
    buf.truncate(info.buffer_size());
    (info.width as usize, info.height as usize, channels, buf)
}

/// For each new pixel along one direction, the first old one it covers and how much it takes of each from there.
type Span = (usize, Vec<f32>);

fn spans(from: usize, to: usize) -> Vec<Span> {
    let step = from as f32 / to as f32;
    (0..to)
        .map(|i| {
            let (a, b) = (i as f32 * step, ((i + 1) as f32 * step).min(from as f32));
            let first = a as usize;
            let last = (b.ceil() as usize).min(from);
            let part = |p: usize| ((p + 1) as f32).min(b) - (p as f32).max(a);
            (first, (first..last).map(|p| part(p) / (b - a)).collect())
        })
        .collect()
}

/// One row, made narrower or wider. The number of channels is fixed when it's compiled, which more than halves its time.
fn across<const CH: usize>(row: &[u8], columns: &[Span], out: &mut [f32]) {
    let (row, out) = (row.as_chunks::<CH>().0, out.as_chunks_mut::<CH>().0);
    for ((first, weights), px) in columns.iter().zip(out) {
        let mut sum = [0f32; CH];
        for (k, p) in weights.iter().zip(&row[*first..]) {
            for c in 0..CH {
                sum[c] += p[c] as f32 * k;
            }
        }
        *px = sum;
    }
}

/// These rows of the new picture. It keeps one old row at a time, so it needs no copy of the whole picture, and it doesn't do
/// a row again that's the same as the last. Most of a light's picture is black, and black rows cost next to nothing.
fn band(src: &[u8], w: usize, ch: usize, columns: &[Span], rows: &[Span], out: &mut [u8]) {
    let across = match ch {
        1 => across::<1>,
        2 => across::<2>,
        3 => across::<3>,
        _ => across::<4>,
    };
    let row = |y: usize| &src[y * w * ch..(y + 1) * w * ch];
    let line = columns.len() * ch;
    let (mut kept, mut lit, mut mid) = (None, false, vec![0f32; line]);
    let mut sum = vec![0f32; line];
    for ((first, weights), out) in rows.iter().zip(out.chunks_exact_mut(line)) {
        sum.fill(0.0);
        for (y, k) in (*first..).zip(weights) {
            if kept.is_none_or(|kept| kept != y && row(kept) != row(y)) {
                lit = row(y).iter().any(|v| *v != 0);
                if lit {
                    across(row(y), columns, &mut mid);
                }
            }
            kept = Some(y);
            if lit {
                sum.iter_mut().zip(&mid).for_each(|(s, v)| *s += v * k);
            }
        }
        out.iter_mut().zip(&sum).for_each(|(o, v)| *o = (v + 0.5) as u8);
    }
}

/// Resize by averaging the area each new pixel covers, one direction at a time.
pub fn shrink(src: &[u8], w: usize, h: usize, ch: usize, nw: usize, nh: usize) -> Vec<u8> {
    let (columns, rows) = (spans(w, nw), spans(h, nh));
    let mut out = vec![0; nw * ch * nh];
    // The desk in colour takes far longer than the rest, so it's shared out. A small picture isn't worth a thread.
    if w * h * ch < 6_000_000 {
        band(src, w, ch, &columns, &rows, &mut out);
        return out;
    }
    let each = nh.div_ceil(4);
    std::thread::scope(|s| {
        for (rows, out) in rows.chunks(each).zip(out.chunks_mut(each * nw * ch)) {
            let columns = &columns;
            s.spawn(move || band(src, w, ch, columns, rows, out));
        }
    });
    out
}

/// A picture at this many pixels across: its height, and its bytes.
fn load(png: &[u8], nw: usize) -> (usize, Vec<u8>) {
    let (w, h, ch, px) = decode(png);
    let nh = (h * nw + w / 2) / w;
    (nh, if nw == w { px } else { shrink(&px, w, h, ch, nw, nh) })
}

fn crop(px: &[u8], w: usize) -> Layer {
    let lit = |i: usize| px[i] != 0;
    let h = px.len() / w;
    let rows: Vec<usize> = (0..h).filter(|y| (0..w).any(|x| lit(y * w + x))).collect();
    let columns: Vec<usize> = (0..w).filter(|x| rows.iter().any(|y| lit(y * w + x))).collect();
    let (Some(&y), Some(&x)) = (rows.first(), columns.first()) else { return Layer { x: 0, y: 0, w: 1, px: vec![0] } };
    let (y2, x2) = (rows[rows.len() - 1], columns[columns.len() - 1]);
    Layer { x, y, w: x2 + 1 - x, px: (y..=y2).flat_map(|y| px[y * w + x..=y * w + x2].iter().copied()).collect() }
}

impl Scene {
    pub fn new(view: &'static View, width: usize) -> Scene {
        let w = width.clamp(320, 8000);
        let mut s = Scene { view, w, h: 0, desk: Vec::new(), gone: [false; 4], lights: Vec::new(), keys: Vec::new() };
        crate::steps::at("scene-new");
        // All at once, because the window's first picture waits for them. One after another they took half of a first opening.
        std::thread::scope(|t| {
            let loading: Vec<_> = view.lights.iter().map(|&(id, png)| t.spawn(move || (id, crop(&load(png, w).1, w)))).collect();
            s.load_desk();
            s.lights = loading.into_iter().map(|l| l.join().expect("the drawing is part of the program")).collect();
        });
        s
    }

    fn load_desk(&mut self) {
        (self.h, self.desk) = load(self.view.desk, self.w);
    }

    pub fn is(&self, view: &View, width: usize) -> bool {
        std::ptr::eq(self.view, view) && self.w == width.clamp(320, 8000)
    }

    /// Which key each pixel of the keyboard's light belongs to: the nearest one.
    fn find_keys(&mut self) {
        let (_, layer) = self.lights.iter().find(|(id, _)| *id == LightId::Keyboard).expect("every view has it");
        let (left, top, size) = self.view.keyboard;
        let scale = self.view.wide / self.w as f32;
        let away = |v: f32, from: f32, long: f32| (from - v).max(v - from - long).max(0.0);
        let mut last = 0;
        let mut nearest = |i: usize| {
            let x = ((layer.x + i % layer.w) as f32 * scale + self.view.left - left) / size;
            let y = ((layer.y + i / layer.w) as f32 * scale + self.view.top - top) / size;
            let far = |k: &Key| away(x, k.x, k.w).powi(2) + away(y, k.y, k.h).powi(2);
            // Most pixels are on the same key as the one before.
            if far(&keys()[last as usize]) == 0.0 {
                return last;
            }
            let mut best = (f32::MAX, 0);
            for (n, k) in keys().iter().enumerate() {
                let d = far(k);
                if d < best.0 {
                    best = (d, n as u8);
                }
            }
            last = best.1;
            last
        };
        self.keys = (0..layer.px.len()).map(|i| if layer.px[i] == 0 { 0 } else { nearest(i) }).collect();
    }

    fn fade(&mut self, gone: [bool; 4]) {
        if gone == self.gone || !self.view.fades {
            return;
        }
        // With no overlays the current pixels are already the clean desk.
        // Reload only when an earlier fade needs to be undone.
        if self.gone.iter().any(|&missing| missing) {
            self.load_desk();
        }
        self.gone = gone;
        let pictures: [&[u8]; 4] = [
            include_bytes!("../ui/gone-kb.png"),
            include_bytes!("../ui/gone-mat.png"),
            include_bytes!("../ui/gone-board.png"),
            include_bytes!("../ui/gone-mouse.png"),
        ];
        for (png, _) in pictures.iter().zip(gone).filter(|(_, gone)| *gone) {
            let change = load(png, self.w).1;
            self.desk.iter_mut().zip(change).for_each(|(d, c)| *d = (*d as i32 + (c as i32 - 128) * 2).clamp(0, 255) as u8);
        }
    }

    /// `w` by `h` pixels of it, with the middle of the desk in the middle. The picture's edges run on past
    /// its end.
    pub fn paint(&mut self, showing: &Showing, w: usize, h: usize) -> Image {
        crate::steps::at("scene-paint");
        self.fade(showing.gone);
        if self.keys.is_empty() && showing.lights[0].as_ref().is_some_and(|l| by_key(&l.effect)) {
            self.find_keys();
        }
        let k = self.w as f32 / self.view.wide;
        let left = (w as f32 / 2.0 + (self.view.left - self.view.middle.0) * k).round() as i32;
        let top = (h as f32 / 2.0 + (self.view.top - self.view.middle.1) * k).round() as i32;
        let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(w as u32, h as u32);
        let out = buf.make_mut_bytes();
        let x0 = (-left).clamp(0, self.w as i32 - 1) as usize;
        let before = left.clamp(0, w as i32) as usize;
        let middle = (self.w - x0).min(w - before);
        for (y, line) in out.chunks_exact_mut(w * 3).enumerate() {
            let from = (y as i32 - top).clamp(0, self.h as i32 - 1) as usize * self.w * 3;
            let row = &self.desk[from..from + self.w * 3];
            let (first, last) = (&row[..3], &row[row.len() - 3..]);
            line[..before * 3].chunks_exact_mut(3).for_each(|p| p.copy_from_slice(first));
            line[before * 3..(before + middle) * 3].copy_from_slice(&row[x0 * 3..(x0 + middle) * 3]);
            line[(before + middle) * 3..].chunks_exact_mut(3).for_each(|p| p.copy_from_slice(last));
        }
        for (id, layer) in &self.lights {
            let slot = LightId::ALL.iter().position(|i| i == id).expect("every light is in the list");
            // The fourth of `gone` is the mouse, which has no light. Memory can't be unplugged.
            let gone = *id != LightId::Ram && showing.gone[slot];
            let Some(light) = showing.lights[slot].as_ref().filter(|l| l.effect != Effect::Off && !gone) else {
                continue;
            };
            let strength = light.brightness.unwrap_or(100) as u32 * 256 / 100;
            let plain = main_colour(light);
            let each: Vec<(Colour, f32)> = match &light.effect {
                e if *id != LightId::Keyboard || !by_key(e) => Vec::new(),
                e => each_key(e, plain),
            };
            let strips = *id == LightId::Board && matches!(light.effect, Effect::Wave(..));
            for (row, line) in layer.px.chunks_exact(layer.w).enumerate() {
                let y = (layer.y + row) as i32 + top;
                if !(0..h as i32).contains(&y) {
                    continue;
                }
                let plain = if strips {
                    let mm = (layer.y + row) as f32 / k + self.view.top;
                    hsl(((mm - self.view.strip.0) / self.view.strip.1).floor().clamp(0.0, 19.0) * 18.0, 0.95, 0.58)
                } else {
                    plain
                };
                for (x, &lit) in line.iter().enumerate() {
                    let at = (layer.x + x) as i32 + left;
                    if lit == 0 || !(0..w as i32).contains(&at) {
                        continue;
                    }
                    let mut a = lit as u32 * strength / 255;
                    let mut c = plain;
                    if !each.is_empty() {
                        let (colour, level) = each[self.keys[row * layer.w + x] as usize];
                        c = colour;
                        a = (a as f32 * level) as u32;
                    }
                    let i = (y as usize * w + at as usize) * 3;
                    for (o, v) in out[i..i + 3].iter_mut().zip([c.0, c.1, c.2]) {
                        *o = ((*o as u32 * (256 - a) + v as u32 * a + 128) >> 8) as u8;
                    }
                }
            }
        }
        crate::steps::at("scene-painted");
        Image::from_rgb8(buf)
    }
}

/// Effects where the keys aren't all alike.
fn by_key(effect: &Effect) -> bool {
    matches!(effect, Effect::Wave(..) | Effect::Wheel(..) | Effect::Starlight(..) | Effect::Painted(_) | Effect::Reactive { .. })
}

/// What's on one of the flat desk's two screens, this many pixels across: Windows' own wallpaper, or a still picture of Rocker.
/// It's never what's really on them.
#[cfg(feature = "jobs")]
pub fn glass(edge: bool, width: usize) -> Image {
    let w = width.clamp(1, 4000);
    let png: &[u8] = if edge { include_bytes!("../ui/private-flat-edge.png") } else { include_bytes!("../ui/private-flat-main.png") };
    let (h, px) = load(png, w);
    Image::from_rgb8(SharedPixelBuffer::clone_from_slice(&px, w as u32, h as u32))
}

/// The mouse on its own, close up, this many pixels across.
pub fn mouse(width: usize) -> Image {
    let w = width.clamp(1, 4000);
    let (source_w, source_h, channels, mut px) = decode(include_bytes!("../ui/mouse.png"));
    assert_eq!(channels, 4);
    // Average premultiplied colours so translucent edges blend with every theme.
    for pixel in px.chunks_exact_mut(4) {
        let alpha = pixel[3] as u16;
        for c in &mut pixel[..3] {
            *c = ((*c as u16 * alpha + 127) / 255) as u8;
        }
    }
    let h = (source_h * w + source_w / 2) / source_w;
    if w != source_w { px = shrink(&px, source_w, source_h, channels, w, h); }
    Image::from_rgba8_premultiplied(SharedPixelBuffer::clone_from_slice(&px, w as u32, h as u32))
}

/// The effect runs through every colour, so it has none of its own.
pub fn rainbow(light: &Light) -> bool {
    matches!(light.effect, Effect::Wave(..) | Effect::Wheel(..) | Effect::Spectrum)
}

/// One colour that stands for a light: its own, or violet for the ones that run through them all.
pub fn main_colour(light: &Light) -> Colour {
    match &light.effect {
        Effect::Solid(c) | Effect::Reactive { colour: c, .. } => *c,
        Effect::Painted(p) => p.most(),
        Effect::Breathing(cs) | Effect::Starlight(cs, _) if !cs.is_empty() => cs[0],
        _ => hsl(280.0, 0.9, 0.62),
    }
}

pub fn hsl(h: f32, s: f32, l: f32) -> Colour {
    let a = s * l.min(1.0 - l);
    let f = |n: f32| {
        let k = (n + h / 30.0) % 12.0;
        ((l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)) * 255.0).round() as u8
    };
    Colour(f(0.0), f(8.0), f(4.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinking_keeps_flat_areas_and_averages_edges() {
        assert_eq!(shrink(&[7; 12], 4, 3, 1, 3, 2), [7; 6]);
        assert_eq!(shrink(&[0, 100, 200, 100], 4, 1, 1, 2, 1), [50, 150]);
    }

    /// The way it was before it was made quicker. Every pixel has to be the same.
    fn plainly(src: &[u8], w: usize, h: usize, ch: usize, nw: usize, nh: usize) -> Vec<u8> {
        let mut mid = vec![0f32; nw * h * ch];
        for y in 0..h {
            for (x, (first, weights)) in spans(w, nw).iter().enumerate() {
                for c in 0..ch {
                    mid[(y * nw + x) * ch + c] = weights.iter().enumerate().map(|(i, k)| src[(y * w + first + i) * ch + c] as f32 * k).sum();
                }
            }
        }
        let mut out = Vec::new();
        for (first, weights) in spans(h, nh) {
            let of = |x: usize| weights.iter().enumerate().fold(0.0, |s, (i, k)| s + mid[(first + i) * nw * ch + x] * k);
            out.extend((0..nw * ch).map(|x| (of(x) + 0.5) as u8));
        }
        out
    }

    #[test]
    fn a_quicker_resize_gives_the_same_pixels() {
        let (w, h, ch, desk) = decode(include_bytes!("../ui/desk.png"));
        assert!(w * h * ch >= 6_000_000, "the one that's shared out");
        let (lw, lh, lch, light) = decode(include_bytes!("../ui/light-kb.png"));
        for nw in [641, 1370, 2700] {
            let nh = (h * nw + w / 2) / w;
            assert!(shrink(&desk, w, h, ch, nw, nh) == plainly(&desk, w, h, ch, nw, nh), "the desk at {nw}");
            assert!(shrink(&light, lw, lh, lch, nw, nh) == plainly(&light, lw, lh, lch, nw, nh), "a light at {nw}");
        }
        // An icon has four channels, and rows that repeat, some of them black.
        let icon: Vec<u8> = (0..48 * 48 * 4).map(|i| if i / 192 % 7 < 3 { 0 } else { (i % 192 * 5 + i / 384) as u8 }).collect();
        for to in [16, 31, 48, 70] {
            assert!(shrink(&icon, 48, 48, 4, to, to) == plainly(&icon, 48, 48, 4, to, to), "an icon at {to}");
        }
    }

    #[test]
    fn light_and_fading_only_change_the_device_they_belong_to() {
        let mut s = Scene::new(&DESK, 640);
        let (w, h) = (s.w, s.h);
        let mut draw = |showing: &Showing| s.paint(showing, w, h).to_rgb8().unwrap().as_bytes().to_vec();
        let dark = draw(&Showing::default());
        let lit = draw(&Showing { lights: [Some(Light::solid(Colour(0, 0xDC, 0xFF))), None, None, None], gone: [false; 4] });
        let faded = draw(&Showing { lights: Default::default(), gone: [false, false, false, true] });
        // The keyboard is in the left half, and the mouse and board in the right.
        let changed = |now: &[u8], right: bool| {
            let half = |i: usize| (i / 3 % w >= w / 2) == right;
            dark.iter().zip(now).enumerate().filter(|(i, (a, b))| half(*i) && a != b).count()
        };
        assert!(changed(&lit, false) > 1000 && changed(&lit, true) == 0);
        assert!(changed(&faded, false) == 0 && changed(&faded, true) > 100);
        // Switching directly between two missing devices forces a clean
        // decode. Its result must match painting from the existing pixels.
        draw(&Showing { lights: Default::default(), gone: [true, false, false, false] });
        assert_eq!(draw(&Showing { lights: Default::default(), gone: [false, false, false, true] }), faded);
        assert_eq!(draw(&Showing::default()), dark, "plugged back in");
    }

    #[cfg(feature = "jobs")]
    #[test]
    fn the_flat_desk_has_the_same_keys_and_the_memory() {
        let mut s = Scene::new(&FLAT, 1492); // one pixel to a step of the drawing
        s.find_keys();
        let layer = &s.lights.iter().find(|(id, _)| *id == LightId::Keyboard).unwrap().1;
        for (i, k) in keys().iter().enumerate() {
            let (left, top, size) = FLAT.keyboard;
            let x = left + (k.x + k.w / 2.0) * size - layer.x as f32;
            let y = top + (k.y + k.h / 2.0) * size - layer.y as f32;
            let at = y as usize * layer.w + x as usize;
            assert!(layer.px[at] == 0 || s.keys[at] as usize == i, "{}", k.name);
        }
        let mut draw = |showing: &Showing| s.paint(showing, 1492, 720).to_rgb8().unwrap().as_bytes().to_vec();
        let dark = draw(&Showing::default());
        let red = Light { effect: Effect::Solid(Colour(255, 0, 0)), brightness: Some(100) };
        // A mouse that's unplugged is nothing to the memory.
        let lit = draw(&Showing { lights: [None, None, None, Some(red)], gone: [false, false, false, true] });
        let across = |i: usize| i / 3 % 1492;
        let changed: Vec<usize> = (0..dark.len()).filter(|i| dark[*i] != lit[*i]).map(across).collect();
        assert!(changed.len() > 5000 && changed.iter().all(|x| (1000..1296).contains(x)));
    }

    #[test]
    fn finds_the_key_under_a_pixel() {
        let mut s = Scene::new(&DESK, 1322); // one pixel to a millimetre
        s.find_keys();
        let layer = &s.lights.iter().find(|(id, _)| *id == LightId::Keyboard).unwrap().1;
        for label in ["Esc", "G", "Space", "Num Enter"] {
            let k = keys().iter().find(|k| k.name == label).unwrap();
            let (left, top) = (DESK.keyboard.0 + k.x - layer.x as f32, DESK.keyboard.1 - DESK.top + k.y - layer.y as f32);
            // The caps are dark, and a dark pixel needs no key, so only the lit ones count.
            let inside = (top as usize + 1..(top + k.h) as usize).flat_map(|y| (left as usize + 1..(left + k.w) as usize).map(move |x| (x, y)));
            let lit: Vec<usize> = inside.map(|(x, y)| y * layer.w + x).filter(|&i| layer.px[i] != 0).collect();
            assert!(lit.len() > 20, "{label} has light around it");
            assert!(lit.iter().all(|&i| keys()[s.keys[i] as usize].name == label), "{label}");
        }
    }

    #[test]
    fn mouse_sits_on_the_current_theme_at_every_size() {
        for width in [180, 700, 820] {
            let picture = mouse(width).to_rgba8().unwrap();
            let pixels = picture.as_slice();
            assert_eq!(pixels[0].a, 0);
            assert_eq!(pixels.last().unwrap().a, 0);
            assert_eq!(pixels[picture.height() as usize / 2 * width + width / 2].a, 255);
        }
    }

    #[test]
    fn a_window_bigger_than_the_picture_is_filled_to_its_edges() {
        let mut s = Scene::new(&DESK, 640);
        let image = s.paint(&Showing::default(), 900, 400).to_rgb8().unwrap();
        assert_eq!((image.width(), image.height()), (900, 400));
        assert!(image.as_bytes().chunks(3).all(|p| p != [0, 0, 0]));
        s.paint(&Showing::default(), 200, 100);
    }
}
