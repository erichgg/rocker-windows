//! Words: shaped once, drawn from a picture of ready letters that a thread of its own fills in.
//!
//! Letters are made at every half pixel of size (whole pixels above 20), so there's a limited number of
//! them at any zoom. Standing still, a letter is drawn at exactly the size it was made, on whole pixels.
//! During a zoom the nearest size is stretched by 2.5% at most.

use crate::wgpu;
use std::collections::HashMap;
use std::sync::{Arc, mpsc};
use std::sync::atomic::{AtomicBool, Ordering};
use swash::scale::{Render, ScaleContext, Source, image::Image};
use swash::zeno::{Format, Vector};
use harfrust as hr;
use swash::FontRef;

pub const ATLAS: u32 = 2048;
pub const LAYERS: u32 = 6;
/// The drawing's weights: small print, small cards, files, chats, projects.
pub const MONO: usize = 5;
const FACES: usize = MONO + 1;
pub const WEIGHTS: [f32; FACES] = [400., 500., 560., 600., 630., 400.];
const SMALLEST: f32 = 6.;
const BIGGEST: f32 = 84.;

/// A size's place in the list: 6, 6.5 … 20, 21 … 84.
fn step(px: f32) -> usize {
    if px <= 20. { ((px.max(SMALLEST) - SMALLEST) * 2.).round() as usize } else { 28 + (px.min(BIGGEST) - 20.).round() as usize }
}
fn step_px(s: usize) -> f32 { if s <= 28 { SMALLEST + s as f32 / 2. } else { 20. + (s - 28) as f32 } }
const STEPS: usize = 28 + 64 + 1;
/// The largest size with its own letters that is no bigger than this.
pub fn settle(px: f32) -> f32 { if px <= 20. { (px * 2.).floor() / 2. } else { px.floor().min(BIGGEST) } }
fn quarters(s: usize) -> usize { if step_px(s) <= 20. { 4 } else { 1 } }

/// The letters past plain English that names and sentences here use.
const MORE: &str = "…–’‘“”·•×→£€éèêëáàâäåãíìîïóòôöõøúùûüçñßÉÖÜÄÅ°²½";
pub fn has(c: char) -> bool { (' '..='~').contains(&c) || MORE.contains(c) }

/// One line of words. Places are in ems, so they hold at every size.
pub struct Line {
    pub weight: u8,
    /// Letter, and where it starts.
    pub at: Vec<(u16, f32)>,
    pub width: f32,
    spaces: Vec<u16>,
}

#[derive(Clone, Copy, Default)]
pub struct Cut { pub from: u16, pub to: u16, pub x: f32, pub width: f32, pub dots: bool }

impl Line {
    fn x(&self, i: usize) -> f32 { self.at.get(i).map_or(self.width, |g| g.1) }

    /// As much as fits, with dots where it's cut.
    pub fn fit(&self, from: usize, room: f32, dots: f32) -> Cut {
        let (x, n) = (self.x(from), self.at.len());
        if self.width - x <= room { return Cut { from: from as u16, to: n as u16, x, width: self.width - x, dots: false } }
        let mut to = from;
        while to < n && self.x(to + 1) - x + dots <= room { to += 1 }
        while to > from && self.spaces.contains(&(to as u16 - 1)) { to -= 1 }
        Cut { from: from as u16, to: to as u16, x, width: self.x(to) - x + dots, dots: true }
    }

    /// Wrapped into `out`, at most its length. Returns how many lines, and whether the last was cut.
    pub fn wrap(&self, room: f32, dots: f32, out: &mut [Cut]) -> (usize, bool) {
        let (mut from, max) = (0usize, out.len());
        for n in 0..max {
            let x = self.x(from);
            if n + 1 == max || self.width - x <= room {
                out[n] = self.fit(from, room, dots);
                return (n + 1, out[n].dots);
            }
            let Some(&brk) = self.spaces.iter().filter(|s| **s as usize > from && self.x(**s as usize) - x <= room).next_back()
                .or_else(|| self.spaces.iter().find(|s| **s as usize > from)) else { out[n] = self.fit(from, room, dots); return (n + 1, out[n].dots) };
            out[n] = self.fit(from, room.max(self.x(brk as usize) - x), dots);
            out[n].to = brk;
            out[n].width = self.x(brk as usize) - x;
            out[n].dots = false;
            if out[n].width > room { out[n] = self.fit(from, room, dots) }
            from = brk as usize + 1;
        }
        (max, false)
    }
}

#[derive(Clone, Copy, Default)]
pub struct Slot { pub u: u16, pub v: u16, pub w: u16, pub h: u16, pub left: i16, pub top: i16 }

/// One weight at one size, on the graphics card.
pub struct Page { pub layer: u32, pub slots: Vec<Slot>, pub px: f32, pub quarters: usize }

struct Made { weight: usize, step: usize, slots: Vec<Slot>, rows: u32, dots: Vec<u8> }

/// Puts letters side by side, for one font at one weight.
pub struct Shape { shaper: hr::Shaper<'static>, plan: hr::ShapePlan, em: f32 }
impl Shape {
    /// The font's tables are read once and kept until the program ends.
    pub fn new(font: &'static [u8], axes: &[(&'static str, f32)]) -> Shape {
        let f = hr::FontRef::from_index(font, 0).expect("a font");
        let data: &'static _ = Box::leak(Box::new(hr::ShaperData::new(&f)));
        let at: &'static _ = Box::leak(Box::new(hr::ShaperInstance::from_variations(&f, axes)));
        let shaper = data.shaper(&f).instance(Some(at)).build();
        let plan = hr::ShapePlan::new(&shaper, hr::Direction::LeftToRight, Some(hr::script::LATIN), None, &Self::plain());
        let em = shaper.units_per_em() as f32;
        Shape { shaper, plan, em }
    }
    /// No joined letters, so there's one letter for each character.
    fn plain() -> [hr::Feature; 3] { [b"liga", b"clig", b"calt"].map(|t| hr::Feature::new(hr::Tag::new(t), 0, ..)) }
    /// Each letter and where it starts, and the whole width, in ems.
    pub fn line(&self, s: &str) -> (Vec<(u16, f32)>, f32) {
        let mut b = hr::UnicodeBuffer::new();
        b.push_str(s);
        b.set_direction(hr::Direction::LeftToRight);
        b.set_script(hr::script::LATIN);
        let b = self.shaper.shape(b, hr::ShapeOptions::new().plan(Some(&self.plan)).features(&Self::plain()));
        let mut x = 0f32;
        let at = b.glyph_infos().iter().zip(b.glyph_positions()).map(|(g, p)| { let at = (g.glyph_id as u16, (x + p.x_offset as f32) / self.em); x += p.x_advance as f32; at }).collect();
        (at, x / self.em)
    }
}

pub struct Words {
    shapes: [Shape; FACES],
    letter: [HashMap<u16, u16>; 2],
    pages: Vec<Option<Page>>,
    asked: Vec<bool>,
    ask: mpsc::Sender<(usize, usize)>,
    made: mpsc::Receiver<Made>,
    lower_priority: Arc<AtomicBool>,
    shelf: (u32, u32),
    pub missing: u32,
    pub dots: [Line; FACES],
    pub bytes: usize,
    /// The letters were thrown away, so whatever was drawn with them has to be drawn again.
    pub afresh: bool,
}

fn font_ref(d: &[u8]) -> FontRef<'_> { FontRef::from_index(d, 0).expect("a font") }
fn axes(w: usize) -> [(&'static str, f32); 2] { [("wght", WEIGHTS[w]), ("opsz", 10.5)] }

impl Words {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Words {
        // Windows' own font, read from this PC. Nothing is bundled.
        static WINDOWS: std::sync::OnceLock<[Vec<u8>; 2]> = std::sync::OnceLock::new();
        let fonts = WINDOWS.get_or_init(|| [system_font(false), system_font(true)]).each_ref().map(Vec::as_slice);
        let letters = fonts.map(|font| {
            let map = font_ref(font).charmap();
            let mut ids: Vec<u16> = (' '..='~').chain(MORE.chars()).map(|c| map.map(c)).collect();
            ids.sort_unstable();
            ids.dedup();
            ids
        });
        let letter = letters.each_ref().map(|ids| ids.iter().enumerate().map(|(i, g)| (*g, i as u16)).collect());
        let (ask, asks) = mpsc::channel();
        let (done, made) = mpsc::channel();
        let lower_priority = Arc::new(AtomicBool::new(false));
        let signal = lower_priority.clone();
        std::thread::Builder::new().name("letters".into()).spawn(move || maker(fonts, letters, asks, done, wake, signal)).unwrap();
        let mut w = Words { shapes: std::array::from_fn(|w| Shape::new(fonts[usize::from(w == MONO)], &axes(w))), letter, pages: (0..FACES * STEPS).map(|_| None).collect(), asked: vec![false; FACES * STEPS], ask, made, lower_priority, shelf: (0, 0), missing: 0, dots: std::array::from_fn(|_| Line { weight: 0, at: vec![], width: 0., spaces: vec![] }), bytes: 0, afresh: false };
        for i in 0..FACES { w.dots[i] = w.line("…", i) }
        w
    }

    pub(crate) fn preview_row<'a>(&self, s: &'a str, room: f32, weight: usize) -> (&'a str, &'a str) {
        crate::thumbs::wrap_row(&self.shapes[weight], s, room)
    }

    pub fn line(&mut self, s: &str, weight: usize) -> Line {
        let (mut at, width) = self.shapes[weight].line(s);
        for g in &mut at { g.0 = *self.letter[usize::from(weight == MONO)].get(&g.0).unwrap_or(&0) }
        Line { weight: weight as u8, spaces: s.chars().enumerate().filter(|c| c.1 == ' ').map(|c| c.0 as u16).collect(), at, width }
    }

    /// Letters of this weight nearest to this size. Asks for the right ones if they aren't there yet.
    pub fn page(&mut self, weight: usize, px: f32) -> Option<&Page> {
        let s = step(px);
        let i = weight * STEPS + s;
        if self.pages[i].is_some() { return self.pages[i].as_ref() }
        self.missing += 1;
        if !self.asked[i] { self.asked[i] = true; let _ = self.ask.send((weight, s)); }
        (1..STEPS).flat_map(|d| [s.checked_sub(d), Some(s + d).filter(|n| *n < STEPS)]).flatten()
            .map(|n| weight * STEPS + n).find(|n| self.pages[*n].is_some()).and_then(|n| self.pages[n].as_ref())
    }

    /// Puts finished letters on the graphics card, at most `most` pages. Returns how many.
    pub fn take(&mut self, queue: &wgpu::Queue, atlas: &wgpu::Texture, most: usize) -> usize {
        for n in 0..most {
            let Ok(m) = self.made.try_recv() else { return n };
            if self.shelf.1 + m.rows > ATLAS { self.shelf = (self.shelf.0 + 1, 0) }
            if self.shelf.0 >= LAYERS {
                // Full, after a very long time at many sizes. Start again: letters are made as they're asked for.
                self.shelf = (0, 0);
                self.pages.iter_mut().for_each(|p| *p = None);
                self.asked.iter_mut().for_each(|a| *a = false);
                self.afresh = true;
            }
            let (layer, y) = self.shelf;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: atlas, mip_level: 0, origin: wgpu::Origin3d { x: 0, y, z: layer }, aspect: wgpu::TextureAspect::All },
                &m.dots,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(ATLAS), rows_per_image: None },
                wgpu::Extent3d { width: ATLAS, height: m.rows, depth_or_array_layers: 1 },
            );
            self.shelf.1 += m.rows;
            self.bytes += m.dots.len();
            let mut slots = m.slots;
            for s in &mut slots { s.v += y as u16 }
            let i = m.weight * STEPS + m.step;
            self.asked[i] = true;
            self.pages[i] = Some(Page { layer, slots, px: step_px(m.step), quarters: quarters(m.step) });
        }
        most
    }

    pub fn first_drawn(&self) { self.lower_priority.store(true, Ordering::Relaxed) }

    pub fn wait(&self) { std::thread::sleep(std::time::Duration::from_micros(200)) }
}

fn maker(fonts: [&'static [u8]; 2], letters: [Vec<u16>; 2], asks: mpsc::Receiver<(usize, usize)>, done: mpsc::Sender<Made>, wake: Arc<dyn Fn() + Send + Sync>, lower_priority: Arc<AtomicBool>) {
    let mut ctx = ScaleContext::new();
    let mut have = vec![false; FACES * STEPS];
    // The sizes a zoom passes through, made ahead whenever nobody is asking. Largest demand first.
    let mut ahead: Vec<(usize, usize)> = [3usize, 2, 4, 0, 1].iter().flat_map(|w| (step(9.)..=step(24.)).map(move |s| (*w, s))).rev().collect();
    let mut wanted: Vec<(usize, usize)> = vec![];
    loop {
        wanted.extend(asks.try_iter());
        let (job, asked) = match wanted.pop() {
            Some(j) => (j, true),
            None => match ahead.pop() { Some(j) => (j, false), None => match asks.recv() { Ok(j) => (j, true), Err(_) => return } },
        };
        if std::mem::replace(&mut have[job.0 * STEPS + job.1], true) && !asked { continue }
        // Only the first frame blocks on us. Keep the default normal priority until it is sent.
        if lower_priority.swap(false, Ordering::Relaxed) { crate::pc::rank(false) }
        let family = usize::from(job.0 == MONO);
        if done.send(make(&mut ctx, fonts[family], &letters[family], job)).is_err() { return }
        if asked { wake() }
    }
}

fn make(ctx: &mut ScaleContext, font: &[u8], letters: &[u16], (weight, step): (usize, usize)) -> Made {
    let mut scaler = ctx.builder(font_ref(font)).size(step_px(step)).hint(false).variations(axes(weight)).build();
    let q = quarters(step);
    let mut images: Vec<Image> = Vec::with_capacity(letters.len() * q);
    for g in letters {
        for s in 0..q {
            images.push(Render::new(&[Source::Outline]).format(Format::Alpha).offset(Vector::new(s as f32 / q as f32, 0.)).render(&mut scaler, *g).unwrap_or_default());
        }
    }
    let mut slots = Vec::with_capacity(images.len());
    let (mut x, mut y, mut tall) = (0u32, 0u32, 0u32);
    // One clear pixel around each, so a stretched letter never picks up its neighbour.
    for i in &images {
        let (w, h) = (i.placement.width, i.placement.height);
        if x + w + 2 > ATLAS { x = 0; y += tall; tall = 0 }
        slots.push(Slot { u: x as u16 + 1, v: y as u16 + 1, w: w as u16, h: h as u16, left: i.placement.left as i16, top: i.placement.top as i16 });
        x += w + 2;
        tall = tall.max(h + 2);
    }
    let rows = y + tall;
    let mut dots = vec![0u8; (ATLAS * rows) as usize];
    for (s, i) in slots.iter().zip(&images) {
        for r in 0..s.h as usize {
            let to = (s.v as usize + r) * ATLAS as usize + s.u as usize;
            dots[to..to + s.w as usize].copy_from_slice(&i.data[r * s.w as usize..(r + 1) * s.w as usize]);
        }
    }
    Made { weight, step, slots, rows, dots }
}

/// Windows 10 may have Segoe UI without its variable weights.
pub(crate) fn system_font(mono: bool) -> Vec<u8> {
    let dir = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts");
    let choices = if mono { ["consola.ttf", "cour.ttf", "segoeui.ttf"] }
                  else { ["SegUIVar.ttf", "segoeui.ttf", "arial.ttf"] };
    choices.iter().find_map(|name| std::fs::read(dir.join(name)).ok()).expect("Windows system font")
}
