//! Films the map on made-up data, one refresh of a 240 Hz screen after another, and checks that a colour that should
//! hold still does, and that no card goes blank when news arrives. It draws through Slint into a picture, so there's no window.
//! `cargo test --release steady -- --nocapture` says what it found. `FILM=near` films one height only.

use super::*;
use crate::gpu::Card as Graphics;
use crate::quiet::{Jobs, NoScreen, NoWindow};
use crate::tree::{NONE, State, What};
use slint::platform::WindowEvent as W;
use slint::platform::femtovg_renderer::FemtoVGWGPURenderer;
use std::cell::Cell;

#[path = "cost.rs"]
pub(crate) mod cost;

const SIZE: (u32, u32) = (2560, 1400);
/// How wide the panel at the side is at this size. A film that takes some of it for the map sees it stand still in a slide.
const SIDE: u32 = 334;
/// One refresh at 239 Hz, in milliseconds.
const TURN: f64 = 1000. / 239.;

/// `tick` counts up with each made-up map: how long ago things were, and what they say, go on with it.
pub(crate) fn made_up(tick: usize) -> Tree {
    let mut t = Tree::default();
    let pc = t.add(NONE, "pc", What::Pc, Kind::Pc, "This PC".into(), 250.);
    t.nodes[pc as usize].usual = true;
    let names = ["Harbor", "Lantern", "Meadow", "Quarry", "Orchard", "Ferry", "Granite", "Willow"];
    for a in 0..4u32 {
        let area = t.add(pc, &format!("a{a}"), What::Area, Kind::Area, names[a as usize].into(), 40. + a as f32 * 85.);
        t.nodes[area as usize].usual = true;
        for p in 0..4u32 {
            let hue = 40. + a as f32 * 85. + p as f32 * 19.;
            let project = t.add(area, &format!("a{a}p{p}"), What::Project, Kind::Project, format!("{} {}", names[(p + a) as usize], p + 1), hue);
            let n = &mut t.nodes[project as usize];
            (n.usual, n.say, n.when) = (true, "What it is, in a line".into(), format!("{} min", tick + 1));
            for c in 0..3u32 {
                let chat = t.add(project, &format!("a{a}p{p}c{c}"), What::Chat, Kind::Chat, format!("Chat about {} and more", names[(c + p) as usize]), hue);
                let n = &mut t.nodes[chat as usize];
                (n.usual, n.say, n.when) = (true, format!("Step {} of the work it was given", tick + c as usize), format!("{} min", tick + 2));
                n.state = if (a + p + c) % 5 == 0 { State::Working } else { State::Quiet };
                for f in 0..2u32 {
                    let file = t.add(chat, &format!("a{a}p{p}c{c}f{f}"), What::File, Kind::File, format!("notes-{f}.md"), hue);
                    t.nodes[file as usize].when = format!("{} min", tick + 5);
                }
            }
            let list = t.add(project, &format!("a{a}p{p}l"), What::List, Kind::More, "44 finished".into(), hue);
            for m in 0..44u32 { t.add(list, &format!("a{a}p{p}l{m}"), What::Chat, Kind::Chat, format!("Done {m}"), hue); }
        }
    }
    t.heat();
    t
}

std::thread_local! {
    /// How long the PC stalls just before the next shot is drawn, in ms. `PC_MAP_REAL_CLOCK=1` lets the drawing ask the real
    /// clock again, to show that the film catches that.
    static STALL: Cell<u64> = const { Cell::new(0) };
}
struct Film { from: Instant, turns: Cell<u32>, ui: Main, app: Rc<RefCell<App>>, win: Rc<NoWindow>, jobs: Jobs, target: crate::wgpu::Texture, ms: Cell<f64> }
struct Shot { px: Vec<u8>, at: Point, zoom: f32 }

impl Film {
    fn new() -> Film { Self::with_wake(Arc::new(|| {})) }
    fn with_wake(wake: Arc<dyn Fn() + Send + Sync>) -> Film {
        // `FILM_SOFT=1` leaves the graphics card alone. It's for what the map does, and never for how it looks or how fast it is.
        let card = if std::env::var_os("FILM_SOFT").is_some() { Graphics::software() } else { Graphics::open() };
        let renderer = FemtoVGWGPURenderer::new(card.instance.clone(), card.device.clone(), card.queue.clone()).unwrap();
        let win = NoWindow::new(renderer);
        let jobs: Jobs = Default::default();
        slint::platform::set_platform(Box::new(NoScreen(win.clone(), jobs.clone()))).unwrap();
        let tree = made_up(0);
        let finder = Finder::new(&tree);
        let app = App::new(Gpu::new(&card.device, &card.queue, (SIZE.0 - SIDE, SIZE.1)), tree, finder, HashMap::new(), wake);
        let target = card.device.create_texture(&crate::wgpu::TextureDescriptor {
            label: Some("a shot"), size: crate::wgpu::Extent3d { width: SIZE.0, height: SIZE.1, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: crate::wgpu::TextureDimension::D2,
            format: crate::wgpu::TextureFormat::Rgba8Unorm, usage: crate::wgpu::TextureUsages::RENDER_ATTACHMENT | crate::wgpu::TextureUsages::COPY_SRC, view_formats: &[],
        });
        let (ui, app) = stage(app);
        if let Ok(test) = std::env::var("PC_MAP_OWN_FILM") { ui.set_product_name(format!("Map preview test {test}").into()) }
        ui.window().dispatch_event(W::ScaleFactorChanged { scale_factor: 1. });
        ui.window().dispatch_event(W::Resized { size: slint::LogicalSize::new(SIZE.0 as f32, SIZE.1 as f32) });
        let (b, u) = (app.clone(), ui.as_weak());
        ui.window().set_rendering_notifier(move |s, _| if let slint::RenderingState::BeforeRendering = s {
            std::thread::sleep(Duration::from_millis(STALL.take()));
            let mut a = b.borrow_mut();
            if std::env::var_os("PC_MAP_REAL_CLOCK").is_some() { a.tick() }
            a.draw(); frame(&u.unwrap(), &a);
        }).unwrap();
        ui.show().unwrap();
        assert_eq!(ui.get_side(), SIDE as f32, "the side panel is another width now");
        show(&ui, &app.borrow());
        let f = Film { from: Instant::now(), turns: Cell::new(0), ui, app, win, jobs, target, ms: Cell::new(1000.) };
        f.ready();
        f
    }
    /// The film's own clock, so every shot is exactly one refresh after the last, however long it took to make. Only this
    /// sets the time. If the drawing asked the real clock, a slow PC would move its own shot, and that looks like a blink.
    fn clock(&self) { let mut a = self.app.borrow_mut(); a.started = Instant::now() - Duration::from_secs_f64(self.ms.get() / 1e3); a.tick() }
    fn turn(&self) {
        self.ms.set(self.ms.get() + TURN);
        slint::platform::update_timers_and_animations();
        for f in std::mem::take(&mut *self.jobs.lock().unwrap()) { f() }
        self.clock();
        self.win.draw(&self.target, SIZE);
        // Windows' software renderer takes frames faster than it draws them, and each one waiting holds memory.
        let a = self.app.borrow();
        if a.frame % 8 == 0 && std::env::var_os("FILM_SOFT").is_some() { a.gpu.finish() }
        drop(a);
        self.turns.set(self.turns.get() + 1);
        if self.turns.get() % 100 == 0 { self.step("still going") }
    }
    /// Where a film is, so one that's stopped says whether it was stuck or only slow, and what kept the map awake.
    fn step(&self, what: &str) {
        let (a, n, s) = (self.app.borrow(), self.turns.get(), self.from.elapsed().as_secs_f32());
        println!("  step {what}: {n} frames in {s:.0} s, {:.0} ms each. moving {}, to measure {}, stand-ins {}, pictures on the way {}", s * 1e3 / n.max(1) as f32, a.active(), a.short, a.makeshift, a.thumbs.waiting);
    }
    fn shot(&self) -> Shot {
        self.turn();
        let a = self.app.borrow();
        Shot { px: a.gpu.pixels(&self.target), at: a.last.origin, zoom: a.last.zoom }
    }
    fn film(&self, n: usize) -> Vec<Shot> { (0..n).map(|_| self.shot()).collect() }
    /// Until every letter and picture is there.
    fn ready(&self) { self.rest(false) }
    /// The same, with no picture still on the way. One picture a frame asks for no more frames, so `ready` can stop before
    /// they've all come. A test that holds them back on purpose needs `ready`.
    fn settled(&self) { self.rest(true) }
    fn rest(&self, all: bool) {
        let mut quiet = 0;
        for _ in 0..2000 {
            self.turn();
            let a = self.app.borrow();
            quiet = if a.active() || a.short || a.makeshift || all && a.thumbs.waiting > 0 { 0 } else { quiet + 1 };
            drop(a);
            if quiet > 20 { self.step("at rest"); return }
            std::thread::sleep(Duration::from_millis(3));
        }
        self.step("never at rest");
        panic!("the map never settled");
    }
    fn act(&self, f: impl FnOnce(&mut App)) { self.clock(); f(&mut self.app.borrow_mut()); show(&self.ui, &self.app.borrow()) }
    /// News that only changes what cards say comes card by card, as the reader sends it. False if it can't.
    fn say(&self, t: &Tree) -> bool {
        let news = t.news(&self.app.borrow().tree);
        let Some((cards, _)) = news else { return false };
        self.act(|a| { a.say(cards.iter().map(|i| crate::tree::Says::of(*i, &t.nodes[*i as usize])), Trust { live: true, ..Trust::default() }); });
        true
    }
    fn arrive(&self, tick: usize) { self.act(|a| { let t = made_up(tick); let f = Finder::new(&t); a.arrive(t, f, Trust { live: true, ..Trust::default() }) }) }

    /// Each card on the screen, the colour most of it has (its paper), and how many points stand out from that: its words.
    fn papers(&self, s: &Shot) -> HashMap<u64, ([u8; 3], u32)> {
        let a = self.app.borrow();
        let mut v = HashMap::new();
        for i in &a.tree.shown {
            let n = &a.tree.nodes[*i as usize];
            if n.kind == Kind::File || n.kind == Kind::More { continue }
            let f = |x: f32, o: f32| (x - o) * s.zoom;
            // Its lower part, inside the edge.
            let (x, x2) = (f(n.r.x + n.r.w * 0.12, s.at.x), f(n.r.x + n.r.w * 0.88, s.at.x));
            let (y, y2) = (f(n.r.y + n.r.h * 0.1, s.at.y), f(n.r.y + n.r.h * 0.9, s.at.y));
            if x < 0. || y < 60. || x2 > (SIZE.0 - SIDE) as f32 || y2 > SIZE.1 as f32 - 60. { continue }
            let mut seen: HashMap<[u8; 3], u32> = HashMap::new();
            for yy in y as u32..=y2 as u32 { for xx in x as u32..=x2 as u32 { *seen.entry(s.at(xx + SIDE, yy)).or_default() += 1 } }
            let paper = *seen.iter().max_by_key(|c| c.1).unwrap().0;
            let words = seen.iter().filter(|c| (0..3).any(|i| c.0[i].abs_diff(paper[i]) > 40)).map(|c| c.1).sum();
            v.insert(n.key, (paper, words));
        }
        v
    }
}

impl Shot {
    fn at(&self, x: u32, y: u32) -> [u8; 3] { let i = ((y * SIZE.0 + x) * 4) as usize; [self.px[i], self.px[i + 1], self.px[i + 2]] }
    /// How bright the map is as a whole, from 0 to 255.
    fn light(&self) -> f64 { let mut s = 0u64; for r in self.px.chunks((SIZE.0 * 4) as usize).skip(60).take(SIZE.1 as usize - 120) { for p in r[SIDE as usize * 4..].chunks(4) { s += p[0] as u64 + p[1] as u64 + p[2] as u64 } } s as f64 / 3. / ((SIZE.0 - SIDE) * (SIZE.1 - 120)) as f64 }
    /// Points on the map that differ from the shot before by more than `most`, once its slide is taken off.
    fn differs(&self, b: &Shot, most: u8) -> (usize, u8) {
        let z = self.zoom;
        let d = |a: f32, b: f32| ((a * z).round() - (b * z).round()) as i32;
        let (dx, dy) = (d(self.at.x, b.at.x), d(self.at.y, b.at.y));
        let (mut n, mut worst) = (0, 0);
        for y in 60..SIZE.1 as i32 - 60 { for x in SIDE as i32..SIZE.0 as i32 {
            let (x2, y2) = (x + dx, y + dy);
            if x2 < SIDE as i32 || x2 >= SIZE.0 as i32 || y2 < 60 || y2 >= SIZE.1 as i32 - 60 { continue }
            let (p, q) = (self.at(x as u32, y as u32), b.at(x2 as u32, y2 as u32));
            let e = (0..3).map(|c| p[c].abs_diff(q[c])).max().unwrap();
            if e > most { n += 1; worst = worst.max(e) }
        } }
        (n, worst)
    }
}

/// What one stretch of film showed.
struct Seen { changed: usize, blip: f64, papers: usize, blank: usize }

fn look(f: &Film, what: &str, shots: &[Shot]) -> Seen {
    let d: Vec<_> = shots.windows(2).map(|w| if w[0].zoom == w[1].zoom { w[1].differs(&w[0], 2) } else { (0, 0) }).collect();
    let l: Vec<f64> = shots.iter().map(Shot::light).collect();
    // One shot that's brighter or darker than the ones on both sides of it is a flicker. A steady change isn't.
    let blip = l.windows(3).map(|w| (w[1] - (w[0] + w[2]) / 2.).abs()).fold(0., f64::max);
    let all: Vec<_> = shots.iter().map(|s| f.papers(s)).collect();
    let (mut papers, mut blank) = (0, 0);
    for (k, (paper, words)) in &all[0] {
        let later = || all.iter().filter_map(|m| m.get(k));
        papers += later().any(|(p, _)| (0..3).any(|c| p[c].abs_diff(paper[c]) > 2)) as usize;
        blank += (*words > 20 && later().any(|(_, w)| w * 2 < *words)) as usize;
    }
    let s = Seen { changed: d.iter().map(|x| x.0).max().unwrap(), blip, papers, blank };
    println!("{what}: {} shots, {} cards | points that changed in one shot: {}, in {} shots | biggest one-shot blip {blip:.4} of 255 | cards whose paper changed: {papers}, that went blank: {blank}", shots.len(), all[0].len(), s.changed, d.iter().filter(|x| x.0 > 0).count());
    if s.changed > 0 && d.iter().any(|x| x.1 > 0) { f.where_from(shots, what) }
    s
}

impl Film {
    /// Where the points changed that shouldn't have: in 64 by 64 squares, with how much and the card that's there. With
    /// `FILM_SAVE` set to a folder, the two shots are kept as well.
    fn where_from(&self, shots: &[Shot], what: &str) {
        let Some(w) = shots.windows(2).filter(|w| w[0].zoom == w[1].zoom).max_by_key(|w| w[1].differs(&w[0], 2).0) else { return };
        let (b, s) = (&w[0], &w[1]);
        let d = |a: f32, b: f32| ((a * s.zoom).round() - (b * s.zoom).round()) as i32;
        let (dx, dy) = (d(s.at.x, b.at.x), d(s.at.y, b.at.y));
        let mut spots: HashMap<(u32, u32), (u32, u8)> = HashMap::new();
        for y in 60..SIZE.1 as i32 - 60 { for x in SIDE as i32..SIZE.0 as i32 {
            let (x2, y2) = (x + dx, y + dy);
            if x2 < SIDE as i32 || x2 >= SIZE.0 as i32 || y2 < 60 || y2 >= SIZE.1 as i32 - 60 { continue }
            let (p, q) = (s.at(x as u32, y as u32), b.at(x2 as u32, y2 as u32));
            let e = (0..3).map(|c| p[c].abs_diff(q[c])).max().unwrap();
            if e > 2 { let v = spots.entry((x as u32 / 64, y as u32 / 64)).or_default(); *v = (v.0 + 1, v.1.max(e)) }
        } }
        let mut v: Vec<_> = spots.into_iter().collect();
        v.sort_by_key(|x| std::cmp::Reverse(x.1.0));
        let a = self.app.borrow();
        println!("  slid by {dx}, {dy}. Camera {:?} then {:?} at {}. {} squares, the most first:", (b.at.x * s.zoom, b.at.y * s.zoom), (s.at.x * s.zoom, s.at.y * s.zoom), s.zoom, v.len());
        for ((x, y), (n, most)) in v.iter().take(14) {
            let p = Point::new(s.at.x + ((x * 64 + 32) as f32 - SIDE as f32) / s.zoom, s.at.y + (y * 64 + 32) as f32 / s.zoom);
            let card = a.tree.shown.iter().map(|i| &a.tree.nodes[*i as usize]).filter(|n| n.r.contains(p)).last();
            println!("  {},{}: {n} points, by up to {most}. {}", x * 64, y * 64, card.map_or("no card".into(), |n| format!("{:?} {}", n.what, n.name)));
        }
        if let Some(to) = std::env::var_os("FILM_SAVE") {
            for (n, s) in [("before", b), ("after", s)] {
                let path = std::path::Path::new(&to).join(format!("{}-{n}.png", what.replace([',', ' '], "-")));
                let mut p = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path).unwrap()), SIZE.0, SIZE.1);
                p.set_color(png::ColorType::Rgba);
                p.write_header().unwrap().write_image_data(&s.px).unwrap();
            }
        }
    }
}

/// Only one film can run in a process, because Slint takes one stand-in for the screen. So this one gets its own. `soft`
/// is for what the map does and never for how it looks: it leaves the graphics card alone.
fn elsewhere(test: &str, soft: bool) -> bool {
    use std::os::windows::process::CommandExt;
    const HERE: &str = "PC_MAP_OWN_FILM";
    if std::env::var_os(HERE).is_some() { return false }
    let name = format!("{}::{test}", module_path!().split_once("::").unwrap().1);
    let exe = std::env::current_exe().unwrap();
    let home = exe.parent().unwrap().join(format!("preview-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let mut run = std::process::Command::new(exe);
    if soft { run.env("FILM_SOFT", "1"); }
    let done = run.args(["--exact", &name, "--nocapture"]).creation_flags(0x08000000)
        .env(HERE, test).env("USERPROFILE", &home).env("LOCALAPPDATA", &home).status().unwrap();
    assert!(done.success());
    true
}

/// The graphics card holds a limited number of pictures of each size. With more in view than that, the map has to come
/// to rest. And once he moves on, the ones he comes to have to get their places, though he touches nothing more.
#[test]
fn pictures_make_room_and_the_map_comes_to_rest() {
    if elsewhere("pictures_make_room_and_the_map_comes_to_rest", false) { return }
    preview_views(&Film::new(), Film::settled)
}

/// Unlike the 21 quiet frames above, use the window's two reasons to redraw: active motion/work or a worker wake.
#[test]
fn previews_finish_on_worker_wakes() {
    if elsewhere("previews_finish_on_worker_wakes", false) { return }
    let (send, wake) = std::sync::mpsc::sync_channel(1);
    let f = Film::with_wake(Arc::new(move || { let _ = send.try_send(()); }));
    // The painters give way to everything else, so on a full processor a picture can take a while.
    let patience = Duration::from_secs(std::env::var("PC_MAP_PATIENCE").ok().and_then(|s| s.parse().ok()).unwrap_or(10));
    preview_views(&f, |f| {
        // How many frames it takes says how busy the PC is, not whether a picture is missing. So it gives up only when
        // nothing new has come for as long as that, and says what every frame was for.
        let (mut frames, mut measuring, mut placing, mut wasted) = (0, 0, 0, 0);
        let (mut left, mut news) = ((0, 0), Instant::now());
        loop {
            let _ = wake.try_recv();
            let retry = f.app.borrow().thumbs.soon;
            let pending = f.app.borrow().thumbs.waiting;
            f.turn();
            let a = f.app.borrow();
            if retry && a.last.put == 0 && a.thumbs.waiting == pending { wasted += 1 }
            let now = (a.thumbs.waiting, a.cards.iter().filter(|c| c.is_none()).count());
            if now != left { (left, news) = (now, Instant::now()) }
            frames += 1; measuring += a.short as u32; placing += a.thumbs.soon as u32;
            let tell = || format!("{frames} frames: {measuring} with cards left to measure, {placing} with places to give away; {wasted} retries without new work; {} pictures on the way", now.0);
            assert!(news.elapsed() < patience, "nothing new came for {patience:?}. {}", tell());
            if a.active() { continue }
            if a.thumbs.waiting == 0 && !a.makeshift {
                println!("  {}", tell());
                assert_eq!(wasted, 0, "a retry neither received nor requested anything");
                return
            }
            drop(a);
            wake.recv_timeout(patience).expect("work outstanding without a wake");
        }
    })
}

/// Many projects with three pictures each, which is what the overview draws pictures of.
fn galleries() -> Tree {
    let mut t = Tree::default();
    let pc = t.add(NONE, "pc", What::Pc, Kind::Pc, "This PC".into(), 250.);
    t.nodes[pc as usize].usual = true;
    for a in 0..4u32 {
        let area = t.add(pc, &format!("a{a}"), What::Area, Kind::Area, format!("Area {a}"), 40. + a as f32 * 85.);
        t.nodes[area as usize].usual = true;
        for p in 0..60u32 {
            let project = t.add(area, &format!("a{a}p{p}"), What::Project, Kind::Project, format!("Harbor {a} {p}"), 40. + p as f32 * 5.);
            let chat = t.add(project, &format!("a{a}p{p}c"), What::Chat, Kind::Chat, "Made-up chat".into(), 40.);
            for k in 0..3u32 {
                let i = t.add(chat, &format!("a{a}p{p}k{k}"), What::Picture, Kind::File, format!("shot-{k}.png"), 40.);
                let n = &mut t.nodes[i as usize];
                (n.path, n.time) = (Some(format!("C:/made/up/{a}-{p}-{k}.png").into()), 1000 + k as i64);
            }
        }
    }
    t.heat();
    t
}

/// How far out every picture on a project's card is drawn, as a small one. The overview draws none at 0.26 or less, and leaves
/// out the ones under 32 points wide: two of a card's three, until 0.296.
fn small() -> f32 { std::env::var("FILM_SMALL").ok().and_then(|v| v.parse().ok()).unwrap_or(0.3) }

/// The pictures the map wants at a view, as it says so itself, and which of those can be seen. None are made for this.
fn wanted(f: &Film, at: Point, z: f32, near: bool) -> (Vec<u64>, Vec<u64>) {
    f.act(|a| { a.thumbs.off = true; a.look_at(at, z); a.measure(true); a.changed += 1 });
    f.turn();
    let all: Vec<(u64, bool)> = { let a = f.app.borrow(); assert_eq!(a.thumbs.wanted.0, a.frame, "nothing was drawn"); a.thumbs.wanted.1.iter().filter(|w| w.1.0 == near).map(|(k, w)| (*k, w.1)).collect() };
    f.act(|a| { a.thumbs.off = false; a.changed += 1 });
    (all.iter().map(|w| w.0).collect(), all.iter().filter(|w| w.1).map(|w| w.0).collect())
}

fn preview_views(f: &Film, ready: impl Fn(&Film)) {
    f.act(|a| { let t = galleries(); let finder = Finder::new(&t); a.arrive(t, finder, Trust { live: true, ..Trust::default() }) });
    f.settled();
    for (near, room, z) in [(true, crate::thumbs::LARGE.2 as usize, 0.6), (false, crate::thumbs::SMALL.2 as usize, small())] {
        assert!(f.app.borrow().tree.overview);
        let spots: Vec<Point> = { let a = f.app.borrow(); let b = a.tree.bounds; (0..48).flat_map(|x| [0.1, 0.35, 0.5, 0.75].map(|y| Point::new(b.x + b.w * x as f32 / 47., b.y + b.h * y))).collect() };
        let views: Vec<(Point, Vec<u64>, Vec<u64>)> = spots.into_iter().map(|p| { let (all, seen) = wanted(f, p, z, near); (p, all, seen) }).collect();
        let full = views.iter().max_by_key(|v| v.1.len()).unwrap();
        let next = views.iter().filter(|v| v.1.len() <= room && !v.1.iter().any(|k| full.1.contains(k))).max_by_key(|v| v.1.len()).unwrap();
        println!("{} pictures at {z}: {} drawn with room for {room}, then {} others", if near { "large" } else { "small" }, full.1.len(), next.1.len());
        assert!(full.1.len() > room && next.1.len() >= 30);
        let there = |v: &[u64]| { let a = f.app.borrow(); v.iter().filter(|k| a.thumbs.has(near, **k)).count() };
        let check = |label: &str, at: Point, keys: &[u64], expected: usize| {
            let from = f.app.borrow().frame;
            f.act(|a| a.look_at(at, z));
            ready(f);
            let a = f.app.borrow();
            let idle = !a.active() && !a.short && !a.makeshift && a.thumbs.waiting == 0;
            println!("  {label} {}/{expected} after {} frames, idle {idle}, {} outstanding", there(keys), a.frame - from, a.thumbs.waiting);
            assert_eq!(there(keys), expected);
            assert!(idle, "{label} still active");
        };
        check("full", full.0, &full.1, room);
        check("moved", next.0, &next.1, next.1.len());
        // More are drawn than there's room for, but not more than he can see: each of those has to win its place, also
        // from cards that were in view a moment ago and are only past the edge now.
        let (p, was, q, seen) = views.iter().filter(|v| v.1.len() > room).find_map(|v| {
            [(200., 0.), (0., 200.), (-200., 0.), (0., -200.)].into_iter().find_map(|(x, y)| {
                let q = Point::new(v.0.x + x / z, v.0.y + y / z);
                let now = wanted(f, q, z, near);
                (now.1.len() <= room && now.0.len() > room && now.1.iter().any(|k| !v.2.contains(k))).then_some((v.0, v.2.clone(), q, now.1))
            })
        }).expect("a view with more drawn than there's room for, and room for what he sees");
        check("before pan", p, &was, was.len().min(room));
        println!("  {} of the next {} already there", there(&seen), seen.len());
        check("after 200 px", q, &seen, seen.len());
    }
}

/// More files than there are places for, and a logo on every project. The projects, by their place in the tree.
fn crowd(f: &Film) -> Vec<u32> {
    // Pictures of the map before this one can still be on their way, and would be counted with this one's.
    f.settled();
    f.act(|a| {
        let mut t = made_up(7);
        let of = |t: &Tree, w: What| (0..t.nodes.len() as u32).filter(|i| t.nodes[*i as usize].what == w).collect::<Vec<_>>();
        for p in of(&t, What::Project) { let n = &mut t.nodes[p as usize]; n.logo = Some(format!("C:/made/up/{}.png", n.id).into()); n.name = format!("{} and the long rest of its name", n.name); }
        for c in of(&t, What::Chat) {
            if !t.nodes[c as usize].id.contains('c') { continue }
            for k in 0..60 { let (id, hue) = (format!("{}more{k}", t.nodes[c as usize].id), t.nodes[c as usize].hue); t.add(c, &id, What::File, Kind::File, format!("page-{k}.md"), hue); }
        }
        t.heat();
        let finder = Finder::new(&t);
        a.arrive(t, finder, Trust { live: true, ..Trust::default() });
    });
    let a = f.app.borrow();
    a.tree.shown.iter().copied().filter(|i| a.tree.nodes[*i as usize].what == What::Project).collect()
}

/// The key a project's logo has among the small pictures.
fn logo(f: &Film, i: u32) -> u64 { f.app.borrow().tree.nodes[i as usize].key ^ 0x1060 }

/// Far out, a file has no picture, but a project has its logo. One past the edge can give its place to a file that was asked
/// for before, and the cards already made still point there. A drag would slide in the file's picture as the logo.
#[test]
fn a_logo_that_slides_in_is_its_own() {
    if elsewhere("a_logo_that_slides_in_is_its_own", false) { return }
    let (send, wake) = std::sync::mpsc::sync_channel(1);
    let f = Film::with_wake(Arc::new(move || { let _ = send.try_send(()); }));
    f.act(|a| {
        let mut t = galleries();
        for n in t.nodes.iter_mut().filter(|n| n.what == What::Project) { n.logo = Some(format!("C:/made/up/{}.png", n.id).into()) }
        let finder = Finder::new(&t);
        a.arrive(t, finder, Trust { live: true, ..Trust::default() });
    });
    f.settled();
    let projects: Vec<u32> = { let a = f.app.borrow(); a.tree.shown.iter().copied().filter(|i| a.tree.nodes[*i as usize].what == What::Project).collect() };
    let logos: std::collections::HashSet<u64> = projects.iter().map(|i| logo(&f, *i)).collect();
    let z = (f.app.borrow().whole().zoom() * 0.5).min(0.1);
    let left = |i: &u32| f.app.borrow().tree.nodes[*i as usize].r.x;
    let edge = projects.iter().copied().min_by(|a, b| left(a).total_cmp(&left(b))).unwrap();
    // Somewhere with more pictures in view than the places left, so the ones left over need the logos' too: only then do
    // the ones past the edge give theirs up early.
    let free = crate::thumbs::SMALL.2 as usize - projects.len();
    let left_over = |p: &Point| wanted(&f, *p, small(), false).1.iter().filter(|k| !logos.contains(k)).count().saturating_sub(free);
    let near = { let b = f.app.borrow().tree.bounds; (0..30).map(|x| Point::new(b.x + b.w * x as f32 / 29., b.y + b.h / 2.)).max_by_key(left_over).unwrap() };
    let over = left_over(&near);
    // Its box ends 60 points left of the screen, so it's drawn, and only a drag brings it in.
    let far = { let a = f.app.borrow(); let r = a.tree.nodes[edge as usize].r; Point::new(r.right() + (150. + a.size.0 / 2.) / z, r.y) };
    f.act(|a| a.look_at(far, z));
    f.ready();
    assert!(f.app.borrow().thumbs.has(false, logo(&f, edge)) && f.app.borrow().fades[0].shows == 0.);
    // What was on the screen before this gives up its places, so only the logos hold any.
    for _ in 0..200 { f.turn() }
    // Every card asks at once, and nothing is put up until he's back out, or how fast this PC is would decide what this shows.
    f.act(|a| { a.thumbs.held = true; a.look_at(near, small()); a.measure(true); });
    f.ready();
    println!("{} projects, {free} places without a logo, {over} pictures left over in view, {} being made", projects.len(), f.app.borrow().thumbs.waiting);
    assert!(f.app.borrow().thumbs.waiting as usize > free, "every picture has a free place, so no logo gives one up and this shows nothing");
    // Which of them has to go depends on the order they came in, so any one that does will do.
    let had: Vec<u64> = logos.iter().copied().filter(|k| f.app.borrow().thumbs.has(false, *k)).collect();
    f.act(|a| { a.thumbs.held = false; a.look_at(far, z) });
    let (mut gave, mut made) = (false, (0, vec![]));
    for n in 0..3000 {
        f.turn();
        let a = f.app.borrow();
        gave |= had.iter().any(|k| !a.thumbs.has(false, *k));
        // While the same cards are on the screen, every place they point to still has the picture it had when they were made.
        let drawn = logos_drawn(&a);
        assert!(drawn.iter().all(|w| logos.contains(w)), "after {n} frames a logo shows a file");
        let when = a.built.map_or(a.frame, |b| b.2);
        if made.0 == when { assert_eq!(made.1, drawn, "after {n} frames") }
        made = (when, drawn);
        if a.thumbs.waiting == 0 { assert!(gave, "none of them gave up its place, so this shows nothing"); return }
        // As the window does it: a frame when a picture is ready. Drawing all the time would leave no processor to make them.
        let wait = Duration::from_millis(if a.active() { 30 } else { 60_000 });
        drop(a);
        let _ = wake.recv_timeout(wait);
    }
    panic!("the pictures never came")
}

/// Whose picture each logo on the cards shows.
fn logos_drawn(a: &App) -> Vec<u64> {
    a.scene.boxes.iter().filter(|b| matches!(b.kind, 2 | 4) && b.from == [0., 0., crate::thumbs::LOGO, 1.]).map(|b| a.thumbs.owner(b.kind == 4, b.shape[2] as u32).unwrap()).collect()
}

/// Far out, the box of a project can come near the screen long before its card does. It's drawn past the edge like
/// everything else, so a drag can slide it in.
#[test]
fn a_box_wider_than_its_card_is_there_to_slide_in() {
    if elsewhere("a_box_wider_than_its_card_is_there_to_slide_in", true) { return }
    let f = Film::new();
    let z = 0.1;
    let i = crowd(&f)[0];
    // The overview gives a project no more room than its card has. A layout that does still has to draw all of its box.
    f.act(|a| a.tree.nodes[i as usize].bw = 9000.);
    let r = f.app.borrow().tree.nodes[i as usize].r;
    // Made again each time, or a short way would only slide what was there.
    let go = |x: f32| { let half = f.app.borrow().size.0 / 2. / z; f.act(|a| { a.look_at(Point::new(x - half, r.y), z); a.changed += 1 }); for _ in 0..3 { f.turn() } };
    go(r.x + r.w / 2.);
    let key = logo(&f, i);
    for _ in 0..400 { if f.app.borrow().thumbs.has(false, key) { break } std::thread::sleep(Duration::from_millis(25)); f.turn() }
    let (x, _) = f.app.borrow_mut().look(|l| l.shape(i));
    // The card is 320 points past the edge, further than anything is drawn, and its box isn't.
    assert!((r.x - x) * z > 70.);
    go(r.x - 320. / z);
    assert!(logos_drawn(&f.app.borrow()).contains(&key));
    // A big project, with the room to show it, whose long name hasn't been measured. Its card is too far off to be measured
    // for itself.
    f.act(|a| { let n = &mut a.tree.nodes[i as usize]; n.name = "a very long name for a project ".repeat(4); a.cards[i as usize] = None; a.changed += 1 });
    go(r.x - 480. / z);
    let x = crate::scene::reach(&f.app.borrow().tree, i, z, 1.).x;
    println!("its box can start {:.0} points before the card", (r.x - x) * z);
    assert!((r.x - x) * z > 200.);
    assert!(logos_drawn(&f.app.borrow()).contains(&key), "a box that was never measured is left out");
}

/// Far out no file shows its picture, and a new one there changes nothing. A logo does, so one that comes when everything
/// else has come to rest still has to be drawn, though he touches nothing.
#[test]
fn a_logo_that_comes_late_is_drawn() {
    if elsewhere("a_logo_that_comes_late_is_drawn", true) { return }
    let f = Film::new();
    let projects = crowd(&f);
    f.act(|a| { a.thumbs.held = true; let (b, z) = (a.tree.bounds, (a.whole().zoom() * 0.5).min(0.1)); a.look_at(Point::new(b.x + b.w / 2., b.y + b.h / 2.), z) });
    f.ready();
    let (waiting, built) = { let a = f.app.borrow(); assert!(a.fades[0].shows == 0. && logos_drawn(&a).is_empty()); (a.thumbs.waiting, a.built.unwrap().2) };
    f.app.borrow_mut().thumbs.held = false;
    // Most are ready and wait, so this takes a few frames, and nothing else makes the cards again. A busy PC can take a
    // while to make the rest, so it waits longer between the last frames instead of drawing more of them.
    for n in 0..40 {
        let was = f.app.borrow().thumbs.waiting;
        f.turn();
        if f.app.borrow().thumbs.waiting == was { if was == 0 { break } std::thread::sleep(Duration::from_millis(100 * (n + 1))) }
    }
    let a = f.app.borrow();
    println!("{waiting} logos came {} frames after the cards were made", a.frame - built);
    assert!(waiting as usize == projects.len() && a.thumbs.waiting == 0 && a.frame - built < 60 && !a.active());
    // In the order the cards are drawn, so each card has its own.
    assert_eq!(logos_drawn(&a), projects.iter().map(|i| a.tree.nodes[*i as usize].key ^ 0x1060).collect::<Vec<_>>());
}

/// Far out, a project's box is wider than its card. While its logo can be seen it counts as in view, or it would give its
/// place to a file. Once the box is past the edge it doesn't.
#[test]
fn a_logo_still_in_view_keeps_its_place() {
    if elsewhere("a_logo_still_in_view_keeps_its_place", true) { return }
    let f = Film::new();
    let z = 0.1;
    let i = crowd(&f)[0];
    // The overview gives a project no more room than its card has. A layout that does still has to draw all of its box.
    f.act(|a| a.tree.nodes[i as usize].bw = 9000.);
    let r = f.app.borrow().tree.nodes[i as usize].r;
    // Made again each time, or a short way would only slide what was there.
    let go = |x: f32| { let half = f.app.borrow().size.0 / 2. / z; f.act(|a| { a.look_at(Point::new(x - half, r.y), z); a.changed += 1 }); for _ in 0..3 { f.turn() } };
    // The right edge of the screen, in the middle of the card. Its logo is asked for.
    go(r.x + r.w / 2.);
    let key = logo(&f, i);
    for _ in 0..400 { if f.app.borrow().thumbs.has(false, key) { break } std::thread::sleep(Duration::from_millis(25)); f.turn() }
    let (x, _) = f.app.borrow_mut().look(|l| l.shape(i));
    println!("the box starts {:.0} points before the card", (r.x - x) * z);
    assert!(x + 45. / z < r.x);
    let seen = || { let a = f.app.borrow(); assert!(a.thumbs.has(false, key)); a.thumbs.in_view(false, key, a.built.map_or(a.frame, |b| b.2)) };
    // The screen ends in the card, then 40 points into the box and before the card, and then before both.
    go(r.x + r.w / 2.);
    assert!(seen());
    go(x + 40. / z);
    assert!(seen(), "its logo can be seen, and counts as past the edge");
    go(x - 10. / z);
    assert!(!seen());
}

#[test]
fn a_colour_that_should_hold_still_does() {
    if elsewhere("a_colour_that_should_hold_still_does", false) { return }
    let f = Film::new();
    let mid = f.app.borrow().middle();
    let mut bad = vec![];
    let mut check = |what: String, shots: &[Shot], holds: bool, words: bool| {
        let s = look(&f, &what, shots);
        // Sliding or standing still, every point is the same one from shot to shot.
        if holds && s.changed > 0 { bad.push(format!("{what}: {} points changed", s.changed)) }
        if s.blip > 0.1 { bad.push(format!("{what}: the whole map blinked by {:.3}", s.blip)) }
        if s.papers > 0 { bad.push(format!("{what}: {} cards changed colour", s.papers)) }
        if words && s.blank > 0 { bad.push(format!("{what}: {} cards went blank", s.blank)) }
    };
    for (name, z) in [("whole map", 0.), ("middle", 0.4f32), ("near", 0.67), ("close", 1.0), ("last cards", 0.8)] {
        if std::env::var("FILM").is_ok_and(|v| v != name) { continue }
        // The last cards are measured last, so a picture that isn't made again when they're done shows there.
        if z > 0. { f.act(|a| {
            let end = a.tree.nodes[*a.tree.shown.last().unwrap() as usize].r;
            let p = if name == "last cards" { Point::new(end.x, end.y) } else { a.hand.cam.to_world(mid) };
            a.look_at(p, z)
        }); f.ready() }
        check(format!("still, {name}"), &f.film(8), true, true);
        // News arrives: only the words that changed may change, and what's left is what a fresh picture would show.
        for t in 1..5 {
            let mut v = f.film(2);
            // Half of it as a whole tree, and half card by card.
            if t % 2 == 0 { f.arrive(t) } else { assert!(f.say(&made_up(t))) }
            v.extend(f.film(14));
            check(format!("news {t}, {name}"), &v, false, true);
            f.ready();
            let was = f.shot();
            f.act(|a| a.changed += 1);
            check(format!("after news {t}, {name}"), &[was, f.shot()], true, true);
        }
        if z == 0. { continue }
        f.act(|a| a.press(mid));
        let v: Vec<Shot> = (0..40).map(|i| { f.act(|a| a.drag(Point::new(mid.x + i as f32 * 3.4, mid.y + i as f32 * 1.7))); f.shot() }).collect();
        check(format!("drag, {name}"), &v, true, true);
        f.act(|a| a.release(mid));
        check(format!("glide, {name}"), &f.film(40), true, true);
        f.ready();
        for (way, by) in [("in", 1.), ("out", -1.)] {
            f.act(|a| a.wheel(mid, by));
            // A slow PC mustn't show in it, so every fifth shot stalls.
            let v: Vec<Shot> = (0..30).map(|n| { STALL.set(if n % 5 == 4 { 45 } else { 0 }); f.shot() }).collect();
            check(format!("zoom {way}, {name}"), &v, false, false);
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// Single cards and a whole tree have to end in the same picture, the same lists at the side, and the same finds.
#[test]
fn cards_by_themselves_draw_the_same_picture() {
    if elsewhere("cards_by_themselves_draw_the_same_picture", false) { return }
    let f = Film::new();
    let mut n = 7usize;
    let mut roll = |m: usize| { n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff; (n >> 8) % m };
    let mut bad: Vec<String> = vec![];
    for round in 0..18 {
        // The overview has only projects, so a chat's card is looked at on the whole map, and in one project.
        let (place, z) = (round % 3, [0., 0.3, 0.5, 0.8, 1.2, 1.][round / 3]);
        f.act(|a| {
            a.steer.compact = place == 0;
            a.steer.pair = (place == 2).then(|| crate::tree::key("a0p0"));
            a.fold(|_| {}, None);
            // In the middle, a card of the kind that's looked at.
            let kind = if place == 0 { What::Project } else { What::Chat };
            let v: Vec<u32> = a.tree.shown.iter().copied().filter(|i| a.tree.nodes[*i as usize].what == kind).collect();
            let r = a.tree.nodes[v[v.len() / 2] as usize].r;
            if z > 0. { a.look_at(Point::new(r.x + r.w / 2., r.y + r.h / 2.), z) } else { let c = a.whole(); a.hand = Hand::new(c) }
        });
        f.settled();
        let chats = { let a = f.app.borrow(); let (at, z) = (a.hand.cam.origin, a.hand.cam.zoom()); let screen = crate::Rect::new(at.x, at.y, a.size.0 / z, a.size.1 / z);
            a.tree.shown.iter().filter(|i| { let n = &a.tree.nodes[**i as usize]; n.what == What::Chat && n.r.intersects(&screen) }).count() };
        println!("round {round}: {}, zoom {z}, {chats} chats on the screen", ["the overview", "the whole map", "one project"][place]);
        assert!(place == 0 || chats > 0, "no chat is on the screen, so this shows nothing");
        let mut t = made_up(round);
        for _ in 0..roll(12) {
            let i = roll(t.nodes.len());
            let n = &mut t.nodes[i];
            if n.what != What::Chat { continue }
            n.state = [State::Quiet, State::Working, State::Asked, State::Failed, State::Waiting][roll(5)];
            n.since = 1000 + roll(9) as i64;
            if roll(3) == 0 { n.name = format!("Named again {}", roll(100)) }
            if roll(3) == 0 { n.say = "Something new".into() }
        }
        t.heat();
        f.act(|a| { a.look_for(); a.typed("named") });
        assert!(f.say(&t), "round {round}");
        let hits = f.app.borrow().steer.hits.clone();
        assert_eq!(hits, Finder::new(&t).find("named"));
        f.act(|a| { a.steer.finding = false; a.steer.typed.clear(); a.steer.hits.clear() });
        f.settled();
        let sides = || { use slint::Model; let a = f.app.borrow(); (f.ui.get_lines().iter().map(|l| format!("{l:?}")).collect::<Vec<_>>(), f.ui.get_waiting(), f.ui.get_working(), a.waiting.clone(), a.at_work.clone(), a.mini_picture().to_rgba8().unwrap().as_bytes().to_vec()) };
        // The projects laid out, and their cards' own words: what's behind the picture, to say what a difference is.
        let there = || { let a = f.app.borrow(); a.tree.shown.iter().map(|i| &a.tree.nodes[*i as usize]).filter(|n| n.what == What::Project).map(|n| n.name.clone()).collect::<Vec<_>>() };
        let (one, by_card, before) = (f.shot(), sides(), there());
        f.act(|a| { let find = Finder::new(&t); a.arrive(t, find, Trust { live: true, ..Trust::default() }) });
        f.settled();
        let (two, whole) = (f.shot(), sides());
        for (what, same) in [("the lines at the side", by_card.0 == whole.0), ("how many wait", by_card.1 == whole.1), ("how many work", by_card.2 == whole.2), ("who waits", by_card.3 == whole.3), ("who works", by_card.4 == whole.4), ("the small map", by_card.5 == whole.5)] {
            if !same { bad.push(format!("round {round}: {what}. Projects laid out: {before:?}, then {:?}", there())) }
        }
        if (one.at, one.zoom) != (two.at, two.zoom) { bad.push(format!("round {round}: the view moved, {:?} {} to {:?} {}", one.at, one.zoom, two.at, two.zoom)) }
        else if two.differs(&one, 0) != (0, 0) { bad.push(format!("round {round}: {:?} points aren't the same", two.differs(&one, 0))) }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
