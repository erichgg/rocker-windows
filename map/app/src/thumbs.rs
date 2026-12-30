//! Small pictures of real things, made on threads of their own and kept on the graphics card in two sizes: the picture
//! itself for a picture, the first lines for a page or code, and what Windows shows for the rest.
//! The card holds a limited number: the ones not seen for longest make room.

use crate::look::{lch, rgb, FAINT, FG, ROW, SOFT};
use crate::pictures;
use crate::text::Shape;
use crate::wgpu;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use swash::FontRef;
use swash::scale::{Render, ScaleContext, Source};
use swash::zeno::Format;

/// Far away, and near.
pub const SMALL: (u32, u32, u32) = (104, 50, 384);
pub const LARGE: (u32, u32, u32) = (408, 196, 64);
pub const MIPS: u32 = 3;
/// How much of its place a logo takes: a square at the left.
pub const LOGO: f32 = LARGE.1 as f32 / LARGE.0 as f32;

#[derive(Clone)]
pub struct Ask { pub light: bool, pub key: u64, pub near: bool, pub view: bool, pub logo: bool, pub path: Option<Arc<str>>, pub name: String, pub hue: f32 }
pub struct Made { pub text: Option<Arc<str>>, pub size: Option<(u32,u32)>, pub key: u64, pub near: bool, pub logo: bool, pub levels: Vec<Vec<u8>> }

/// The margin is drawn too. Only a refusal on screen lets it surrender its places early.
struct Shelf { owner: Vec<Option<u64>>, seen: Vec<u32>, place: HashMap<u64, u32>, asked: HashSet<u64>, next: usize, refused: u32,
    visible: Vec<u32>, short: u32, priority: bool }

impl Shelf {
    fn new(n: u32) -> Self {
        Self { owner: vec![None; n as usize], seen: vec![0; n as usize], place: HashMap::new(), asked: HashSet::new(), next: 0,
            refused: 0, visible: vec![0; n as usize], short: 0, priority: false }
    }

    fn hit(&mut self, key: u64, now: u32, view: bool) -> Option<u32> {
        let p = *self.place.get(&key)?;
        if view { self.visible[p as usize] = now }
        self.seen[p as usize] = now;
        Some(p)
    }

    fn free(&self, p: usize, now: u32) -> bool { self.seen[p] == 0 || now - self.seen[p] > KEPT }

    // Count a margin hit so we know it's still drawn when priority ends. Until then
    // it can't take back a place that was released for a visible card.
    fn available(&self, p: usize, now: u32) -> bool {
        self.free(p, now) || self.priority && self.seen[p] == now && self.visible[p] != now
    }

    /// Where it went, and whether that place was given up early: the last cards made can still point there.
    fn put(&mut self, key: u64, now: u32) -> Option<(u32, bool)> {
        self.asked.remove(&key);
        let len = self.owner.len();
        let p = (0..len).map(|i| (self.next + i) % len).find(|p| self.free(*p, now))?;
        self.next = p + 1;
        let early = self.owner[p].is_some() && self.seen[p] == 0;
        if let Some(o) = self.owner[p].replace(key) { self.place.remove(&o); }
        self.seen[p] = now - 1;
        self.place.insert(key, p as u32);
        Some((p as u32, early))
    }
}

/// What's wanted, newest first: he's looking at the last ones asked for.
#[derive(Default)]
struct Line { asks: Mutex<Vec<Ask>>, bell: Condvar }

pub struct Thumbs { pub pages: HashMap<u64,Arc<str>>, pub sizes: HashMap<u64,(u32,u32)>, shelves: [Shelf; 2], line: Arc<Line>, made: mpsc::Receiver<Made>, pub waiting: u32, pub soon: bool, pub refused: bool,
    /// The cards have to be made again, however far out he is. A picture was put over one that they still point to, past the
    /// edge, or a logo came, which shows where no other picture does.
    pub over: bool,
    /// For a test: pictures are made, but don't come yet.
    #[cfg(test)]
    pub held: bool,
    /// For a test: what the newest frame wanted, by key, and whether it's the large one, and in view.
    #[cfg(test)]
    pub wanted: (u32, HashMap<u64, (bool, bool)>),
    /// None are made or shown, only their places.
    pub off: bool }

/// How many frames a picture keeps its place after it was last in view.
const KEPT: u32 = 120;

impl Thumbs {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Thumbs {
        let line = Arc::new(Line::default());
        let (done, made) = mpsc::channel();
        for i in 0..2 {
            let (line, done, wake) = (line.clone(), done.clone(), wake.clone());
            std::thread::Builder::new().name(format!("thumbnails {i}")).spawn(move || {
                crate::pc::rank(false);
                pictures::begin();
                let mut p = Painter::new();
                loop {
                    let a = {
                        let mut q = line.asks.lock().unwrap();
                        loop { if let Some(a) = q.pop() { break a } q = line.bell.wait(q).unwrap() }
                    };
                    let size = if !a.logo && pictures::is(&a.name.rsplit('.').next().unwrap_or("").to_ascii_lowercase()) {
                        a.path.as_deref().and_then(|p|p.lines().find_map(|s|pictures::size(Path::new(s))))
                    } else {None};
                    let mut text = None;
                    let full = p.paint(&a, &mut text);
                    let levels = if a.near {
                        let half = shrink(&full, LARGE.0, LARGE.1, LARGE.0 / 2, LARGE.1 / 2);
                        let quarter = shrink(&half, LARGE.0 / 2, LARGE.1 / 2, LARGE.0 / 4, LARGE.1 / 4);
                        vec![full, half, quarter]
                    } else { vec![shrink(&full, LARGE.0, LARGE.1, SMALL.0, SMALL.1)] };
                    if done.send(Made { text, size, key: a.key, near: a.near, logo: a.logo, levels }).is_err() { return }
                    wake();
                }
            }).expect("a thread");
        }
        Self::empty(line, made)
    }

    fn empty(line: Arc<Line>, made: mpsc::Receiver<Made>) -> Self {
        Thumbs { pages:HashMap::new(), sizes:HashMap::new(), shelves: [Shelf::new(SMALL.2), Shelf::new(LARGE.2)], line, made, waiting: 0, soon: false, refused: false, over: false, #[cfg(test)] held: false, #[cfg(test)] wanted: Default::default(), off: false }
    }

    /// Where this card's picture is, if it's there. Asks for it if not. Falls back to the other size.
    pub fn place(&mut self, now: u32, a: Ask) -> Option<(bool, u32)> {
        #[cfg(test)]
        {
            if self.wanted.0 != now { self.wanted = (now, HashMap::new()) }
            // A large one that has no room is asked for again as a small one. It's still a large one that's wanted.
            let w = self.wanted.1.entry(a.key).or_default();
            *w = (w.0 || a.near, w.1 || a.view);
        }
        if self.off { return None }
        let (key, near, view) = (a.key, a.near, a.view);
        let s = &mut self.shelves[near as usize];
        if let Some(p) = s.hit(key, now, view) { return Some((near, p)) }
        // With no room for it, asking would only make it, drop it, and ask again, for as long as it's in view.
        if !s.asked.contains(&key) && (s.priority && !view || (0..s.owner.len()).filter(|p| s.available(*p, now)).count() <= s.asked.len()) {
            s.refused = now;
            if view { s.short = now }
            return if near { self.place(now, Ask { near: false, ..a }) } else { None }
        }
        if s.asked.insert(key) {
            self.waiting += 1;
            self.line.asks.lock().unwrap().push(a);
            self.line.bell.notify_one();
        }
        let s = &mut self.shelves[!near as usize];
        s.hit(key, now, view).map(|p| (!near, p))
    }

    /// Wait until every card has had its say. A hit in the margin can come before a miss on screen.
    pub fn look_ahead(&mut self, now: u32) {
        self.refused = false;
        self.soon = false;
        for s in &mut self.shelves {
            self.refused |= s.refused == now;
            s.priority = s.short == now || s.priority && !s.asked.is_empty();
            if s.priority {
                // Reserve only the places outside the view for the next pass. A painter wakes us on completion.
                for (seen, visible) in s.seen.iter_mut().zip(&s.visible) {
                    if *visible != now { *seen = 0 }
                }
                self.soon |= s.short == now && s.seen.iter().filter(|t| **t == 0).count() > s.asked.len();
            } else if s.refused == now && s.asked.is_empty() {
                // Only the margin is short. Let the painters wake us first. Once they're done,
                // give it places outside even the margin instead of drawing until they age out.
                for seen in &mut s.seen {
                    if *seen != now {
                        *seen = 0;
                        self.soon = true;
                    }
                }
            }
        }
    }

    /// Whether the picture itself is there, large or small, and not only the other size.
    /// Whether it's there, and counted as on the screen in that frame.
    #[cfg(test)]
    pub fn in_view(&self, near: bool, key: u64, now: u32) -> bool { let s = &self.shelves[near as usize]; s.place.get(&key).is_some_and(|p| s.visible[*p as usize] == now) }
    #[cfg(test)]
    pub fn owner(&self, near: bool, place: u32) -> Option<u64> { self.shelves[near as usize].owner[place as usize] }
    #[cfg(test)]
    pub fn has(&self, near: bool, key: u64) -> bool { self.shelves[near as usize].place.contains_key(&key) }

    /// Puts finished pictures on the graphics card, at most `most`. Returns how many.
    pub fn take(&mut self, queue: &wgpu::Queue, small: &wgpu::Texture, large: &wgpu::Texture, now: u32, most: usize) -> usize {
        #[cfg(test)]
        if self.held { return 0 }
        for n in 0..most {
            let Ok(m) = self.made.try_recv() else { return n };
            self.waiting -= 1;
            let Some((p, early)) = self.shelves[m.near as usize].put(m.key, now) else { continue };
            self.over |= early || m.logo;
            if let Some(text) = m.text {
                // At most one short excerpt for each active thumbnail.
                if self.pages.len() >= 512 {
                    self.pages.retain(|key, _| self.shelves.iter().any(|s| s.place.contains_key(key)));
                }
                self.pages.insert(m.key, text);
            } else { self.pages.remove(&m.key); }
            if let Some(size)=m.size {
                if self.sizes.len()>=512 { self.sizes.retain(|key,_|self.shelves.iter().any(|s|s.place.contains_key(key))); }
                self.sizes.insert(m.key,size);
            }
            let (tex, (w, h, _)) = if m.near { (large, LARGE) } else { (small, SMALL) };
            for (l, d) in m.levels.iter().enumerate() {
                let (w, h) = (w >> l, h >> l);
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture: tex, mip_level: l as u32, origin: wgpu::Origin3d { x: 0, y: 0, z: p }, aspect: wgpu::TextureAspect::All },
                    d,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None },
                    wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                );
            }
        }
        most
    }
}

/// Smaller by averaging the area under each new pixel.
fn shrink(d: &[u8], w: u32, h: u32, w2: u32, h2: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((w2 * h2 * 4) as usize);
    let (fx, fy) = (w as f32 / w2 as f32, h as f32 / h2 as f32);
    for y in 0..h2 { for x in 0..w2 {
        let (x0, x1, y0, y1) = (x as f32 * fx, (x + 1) as f32 * fx, y as f32 * fy, (y + 1) as f32 * fy);
        let mut s = [0f32; 3];
        for yy in y0 as u32..(y1.ceil() as u32).min(h) { for xx in x0 as u32..(x1.ceil() as u32).min(w) {
            let a = (x1.min(xx as f32 + 1.) - x0.max(xx as f32)) * (y1.min(yy as f32 + 1.) - y0.max(yy as f32));
            let i = ((yy * w + xx) * 4) as usize;
            for c in 0..3 { s[c] += d[i + c] as f32 * a }
        } }
        out.extend(s.map(|v| (v / fx / fy).round() as u8));
        out.push(255);
    } }
    out
}

/// Ordinary, bold, and code.
type Face = (&'static [u8], &'static [(&'static str, f32)]);
struct Painter { faces: [(Face, Shape); 3], scale: ScaleContext, px: Vec<u8> }
const W: u32 = LARGE.0;
const H: u32 = LARGE.1;

impl Painter {
    fn new() -> Painter {
        static FONTS: std::sync::OnceLock<[Vec<u8>; 2]> = std::sync::OnceLock::new();
        let [font, mono] = FONTS.get_or_init(|| [crate::text::system_font(false), crate::text::system_font(true)]).each_ref().map(Vec::as_slice);
        let faces: [Face; 3] = [(font, &[("wght", 400.), ("opsz", 10.5)]), (font, &[("wght", 650.), ("opsz", 10.5)]), (mono, &[])];
        Painter { faces: faces.map(|f| (f, Shape::new(f.0, f.1))), scale: ScaleContext::new(), px: vec![] }
    }
    fn dot(&mut self, x: i32, y: i32, c: [u8; 3], a: f32) {
        if x < 0 || y < 0 || x >= W as i32 || y >= H as i32 { return }
        let i = ((y as u32 * W + x as u32) * 4) as usize;
        for k in 0..3 { self.px[i + k] = (self.px[i + k] as f32 + (c[k] as f32 - self.px[i + k] as f32) * a) as u8 }
    }
    fn words(&mut self, s: &str, x: f32, y: f32, size: f32, bold: bool, mono: bool, c: [u8; 3]) {
        let ((data, axes), shape) = &self.faces[if mono { 2 } else { bold as usize }];
        let at = shape.line(s).0;
        let mut sc = self.scale.builder(FontRef::from_index(data, 0).unwrap()).size(size).variations(axes.iter().copied()).build();
        let made: Vec<_> = at.iter().map(|(g, at)| (x + at * size, Render::new(&[Source::Outline]).format(Format::Alpha).render(&mut sc, *g))).collect();
        for (x, i) in made {
            let Some(i) = i else { continue };
            for r in 0..i.placement.height as i32 { for q in 0..i.placement.width as i32 {
                let a = i.data[(r * i.placement.width as i32 + q) as usize];
                if a > 0 { self.dot(x.round() as i32 + i.placement.left + q, y as i32 - i.placement.top + r, c, a as f32 / 255.) }
            } }
        }
    }

    fn paint(&mut self, a: &Ask, text: &mut Option<Arc<str>>) -> Vec<u8> {
        let back = if a.logo { if a.light { lch(0.925, 0.05, a.hue) } else { lch(0.3, 0.055, a.hue) } } else { rgb(crate::look::colour(a.light, ROW)) };
        self.px = back.into_iter().chain([255]).cycle().take((W * H * 4) as usize).collect();
        let found = a.path.as_deref().and_then(|p| p.lines().map(Path::new).find(|p| p.is_file()));
        if a.logo {
            if let Some(px) = found.and_then(|p| pictures::small(p, H, H, true)) { self.lay(&px, H, H, 0) }
            return std::mem::take(&mut self.px);
        }
        let end = a.name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        let picture = found.and_then(|p| if pictures::is(&end) { pictures::small(p, W, H, false) } else if matches!(end.as_str(), "pdf" | "docx" | "pptx" | "xlsx" | "mp4" | "mov") { pictures::windows(p, W, H) } else { None });
        if let Some(px) = picture { self.lay(&px, W, H, 0); return std::mem::take(&mut self.px) }
        match found.and_then(first_words) {
            Some(t) => {
                self.page(&t, &end, a);
                *text = Some(t.into());
            }
            None => {
                let (soft, faint) = (rgb(crate::look::colour(a.light, SOFT)), rgb(crate::look::colour(a.light, FAINT)));
                let kind = if a.name.contains('.') && end.len() <= 6 { end.to_uppercase() } else { "?".into() };
                self.words(&kind, 24., 88., 44., true, false, lch(0.6, 0.1, a.hue));
                self.words(if found.is_some() { "No picture for this kind" } else if a.path.is_some() { "It isn't there any more" } else { "No file to show" }, 24., 130., 17., false, false, if found.is_some() { soft } else { faint });
            }
        }
        std::mem::take(&mut self.px)
    }

    fn lay(&mut self, px: &[u8], w: u32, h: u32, x: i32) {
        for y in 0..h.min(H) { for i in 0..w { let k = ((y * w + i) * 4) as usize; self.dot(x + i as i32, y as i32, [px[k], px[k + 1], px[k + 2]], px[k + 3] as f32 / 255.) } }
    }

    /// The top of a page, or of some code, the way it would look on paper.
    fn page(&mut self, t: &str, end: &str, a: &Ask) {
        let (fg, faint) = (rgb(crate::look::colour(a.light, FG)), rgb(crate::look::colour(a.light, FAINT)));
        let code = !matches!(end, "md" | "txt" | "html" | "htm" | "");
        let size = if code { 20.5 } else { 22. };
        let pad = 14.;
        let mut row = 0;
        let mut source = t.lines().filter(|l| !l.trim().is_empty()).peekable();
        while let Some(line) = source.next() {
            let line = line.trim_end();
            let head = !code && line.starts_with('#');
            let text = if code {
                line.replace('\t', "    ")
            } else {
                let line = line.trim();
                if line.starts_with("---") || line.starts_with("```") || line.starts_with("|--") || line.starts_with("<!") { continue }
                line.trim_start_matches(['#', '-', '*', '>', ' ']).replace("**", "").replace('`', "").replace(" | ", "   ").trim_matches(['|', ' ']).to_owned()
            };
            let ink = if !code { fg }
                else if ["//", "#", "/*", "*"].iter().any(|&p| line.trim_start().starts_with(p)) { faint }
                else if line.starts_with(' ') { fg }
                else { lch(if a.light { 0.38 } else { 0.78 }, 0.1, a.hue) };
            let mut rest = text.as_str();
            while !rest.is_empty() {
                let shape = &self.faces[if code { 2 } else { head as usize }].1;
                let room = (W as f32 - pad * 2.) / size;
                let (part, tail) = wrap_row(shape, rest, room);
                let baseline = 28. + row as f32 * 31.;
                if row == 5 && (!tail.is_empty() || source.peek().is_some()) {
                    let (last, _) = wrap_row(shape, rest, room - shape.line("…").1);
                    self.words(&format!("{}…", last.trim_end()), pad, baseline, size, head, code, ink);
                    return
                }
                self.words(part, pad, baseline, size, head, code, ink);
                row += 1;
                if row == 6 { return }
                rest = tail;
            }
        }
        if row == 0 { self.words("Empty", pad, 38., 17., false, false, faint) }
    }
}

/// Measure the actual font. Preserve the remainder of a long identifier or URL.
pub(crate) fn wrap_row<'a>(shape: &Shape, text: &'a str, room: f32) -> (&'a str, &'a str) {
    if text.is_empty() { return ("", "") }
    let ends: Vec<_> = text.char_indices().take(96).map(|(i, c)| i + c.len_utf8()).collect();
    let fit = ends.partition_point(|&end| shape.line(&text[..end]).1 <= room);
    let end = ends[fit.saturating_sub(1)];
    if end == text.len() { return (text, "") }
    let at = text[..end].rfind(char::is_whitespace)
        .filter(|&i| !text[..i].trim().is_empty() && !text[end..].starts_with(char::is_whitespace))
        .unwrap_or(end);
    (text[..at].trim_end(), text[at..].trim_start())
}

/// The start of a text file. None if it isn't text.
fn first_words(p: &Path) -> Option<String> { words(p, 6000) }
pub fn words(p: &Path, most: u64) -> Option<String> {
    use std::io::Read;
    let mut b = vec![];
    std::fs::File::open(p).ok()?.take(most).read_to_end(&mut b).ok()?;
    if b.contains(&0) { return None }
    let mut s = String::from_utf8_lossy(&b).trim_start_matches('\u{feff}').to_owned();
    let low = s.trim_start().to_ascii_lowercase();
    if low.starts_with("<!doctype") || low.starts_with("<html") { s = undressed(p, most as usize)? }
    Some(s)
}

/// The words of a web page, without its tags, scripts, and styles.
fn undressed(p: &Path, most: usize) -> Option<String> {
    use std::io::Read;
    let mut b = vec![];
    std::fs::File::open(p).ok()?.take(400_000).read_to_end(&mut b).ok()?;
    let s = String::from_utf8_lossy(&b).into_owned();
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(i) = rest.find('<') {
        out.push_str(rest[..i].trim());
        rest = &rest[i..];
        let low: String = rest.chars().take(8).collect::<String>().to_ascii_lowercase();
        let skip = ["script", "style", "svg"].into_iter().find(|t| low.starts_with(&format!("<{t}")));
        let end = match skip { Some(t) => rest.find(&format!("</{t}")).and_then(|i| rest[i..].find('>').map(|j| i + j)), None => rest.find('>') };
        let Some(end) = end else { break };
        let tag = low.trim_start_matches(['<', '/']);
        if ["p", "div", "h1", "h2", "h3", "li", "tr", "br", "section", "title", "td"].iter().any(|t| tag.starts_with(t)) { out.push('\n') } else if !out.ends_with([' ', '\n']) { out.push(' ') }
        rest = &rest[end + 1..];
        if out.len() > most { break }
    }
    for (a, b) in [("&amp;", "&"), ("&lt;", "<"), ("&gt;", ">"), ("&nbsp;", " "), ("&#39;", "'"), ("&quot;", "\""), ("&rsquo;", "’")] { out = out.replace(a, b) }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_rows_fit_and_preserve_long_words_and_code() {
        let painter = Painter::new();
        for (_, shape) in &painter.faces {
            for input in ["WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW", "Some words with an exceptionally_long_identifier_attached_to_a_url and details", "  const newest = threads.filter(t => t.unread)", "résumé • café"] {
                let mut rest = input;
                let mut result = String::new();
                while !rest.is_empty() {
                    let (row, tail) = wrap_row(shape, rest, 17.);
                    assert!(shape.line(row).1 <= 17.);
                    assert!(tail.len() < rest.len());
                    result.push_str(row);
                    rest = tail;
                }
                assert_eq!(result.replace(' ', ""), input.replace(' ', ""));
            }
        }
    }

    // Finish two synthetic requests per frame, just as draw does. Stop on the first idle frame.
    fn settle(t: &mut Thumbs, now: &mut u32, near: bool, count: u64, view: impl Fn(u64) -> bool) -> usize {
        for _ in 0..1000 {
            *now += 1;
            let mut q = t.line.asks.lock().unwrap();
            for a in (0..2).filter_map(|_| q.pop()) {
                t.waiting -= 1;
                t.shelves[a.near as usize].put(a.key, *now);
            }
            drop(q);
            for key in 0..count {
                t.place(*now, Ask { light: false, key, near, view: view(key), logo: false, path: None, name: String::new(), hue: 0. });
            }
            t.look_ahead(*now);
            if !t.soon && t.waiting == 0 {
                return (0..count).filter(|&k| view(k) && t.has(near, k)).count()
            }
        }
        panic!("previews never settled")
    }

    #[test]
    fn a_full_queue_waits_for_the_painter() {
        let mut t = Thumbs::empty(Arc::default(), mpsc::channel().1);
        // One old picture is outside the drawing. All remaining places have a painter on the way.
        let count = SMALL.2 as u64;
        t.shelves[0].put(count, 2).unwrap();
        let draw = |t: &mut Thumbs, now| {
            for key in 0..count {
                t.place(now, Ask { key, near: false, view: key < count - 1, logo: false, path: None, name: String::new(), hue: 0., light: false });
            }
            t.look_ahead(now);
        };
        draw(&mut t, 3);
        assert_eq!(t.waiting, SMALL.2 - 1);
        // Freeze the painters. Count only frames the map asks for on its own.
        let mut extra = 0;
        while t.soon && extra < KEPT {
            extra += 1;
            draw(&mut t, 3 + extra);
        }
        assert_eq!(extra, 0, "no new picture or unclaimed place");
        // Once the painters finish, the margin can still claim the old picture's place.
        let mut now = 3;
        assert_eq!(settle(&mut t, &mut now, false, count, |k| k < count - 1), count as usize - 1);
        assert!(t.has(false, count - 1));
    }

    #[test]
    fn an_idle_margin_claims_only_the_place_outside_the_drawing() {
        let mut t = Thumbs::empty(Arc::default(), mpsc::channel().1);
        let mut now = 0;
        let count = SMALL.2 as u64;
        assert_eq!(settle(&mut t, &mut now, false, count, |_| true), count as usize);
        // Replace the last picture. Keep all the others, including the one in the margin.
        for retry in [true, false] {
            now += 1;
            for key in (0..count - 1).chain([count]) {
                t.place(now, Ask { key, near: false, view: key < count - 2, logo: false, path: None, name: String::new(), hue: 0., light: false });
            }
            t.look_ahead(now);
            assert_eq!(t.soon, retry);
        }
        assert_eq!(t.waiting, 1);
        assert!(t.shelves[0].asked.contains(&count));
        assert_eq!(t.shelves[0].seen.iter().filter(|s| **s == 0).count(), 1);
    }

    #[test]
    fn ending_priority_does_not_retry_a_margin_already_full() {
        let mut t = Thumbs::empty(Arc::default(), mpsc::channel().1);
        let mut now = 0;
        let count = SMALL.2 as u64;
        settle(&mut t, &mut now, false, count, |_| true);
        t.shelves[0].priority = true;
        now += 1;
        for key in 0..=count {
            t.place(now, Ask { key, near: false, view: key < count - 1, logo: false, path: None, name: String::new(), hue: 0., light: false });
        }
        t.look_ahead(now);
        assert!(t.refused && !t.soon && t.waiting == 0);
    }

    #[test]
    fn visible_previews_win_after_a_short_pan() {
        let mut t = Thumbs::empty(Arc::default(), mpsc::channel().1);
        let mut now = 0;
        // The 0.3 view in steady draws 12 columns of 33. A 200 px pan brings the last two on screen.
        let view = |k: u64| (5..29).contains(&(k % 33));
        assert_eq!(settle(&mut t, &mut now, false, 396, |k| k < 330 && view(k)), 240);
        assert_eq!(settle(&mut t, &mut now, false, 396, view), 288);
        assert_eq!(settle(&mut t, &mut now, false, 396, |_| true), 384);
        assert_eq!(settle(&mut t, &mut now, false, 396, |k| k >= 12), 384);
    }

    #[test]
    fn large_previews_settle_even_when_every_place_is_taken() {
        let mut t = Thumbs::empty(Arc::default(), mpsc::channel().1);
        let mut now = 0;
        assert_eq!(settle(&mut t, &mut now, true, 81, |_| true), 64);
        assert_eq!(settle(&mut t, &mut now, true, 81, |k| k >= 32), 49);
    }
}
