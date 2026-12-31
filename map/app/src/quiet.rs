//! The same map drawn off screen, for checking it without a window: real input goes through Slint, and pictures of what
//! it shows are saved. `pc-map picture FILE.png [live] [keys...]`, where a key is `home`, `zoom=0.5`, `find=words`,
//! `enter`, `esc`, `space`, `next`, `menu`, or `wait`.

use crate::app::{App, frame, show, stage};
use crate::find::Finder;
use crate::gpu::{Card, Gpu};
use crate::{Main, Point, pc, save, wgpu, window};
use slint::ComponentHandle;
use slint::platform::femtovg_renderer::FemtoVGWGPURenderer;
use slint::platform::{Key, Platform, Renderer, WindowAdapter, WindowEvent as W};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// His full screen, or another window's size, such as PC_MAP_PICTURE=1280x800.
static SIZE: std::sync::LazyLock<(u32, u32)> = std::sync::LazyLock::new(|| std::env::var("PC_MAP_PICTURE").ok().and_then(|s| { let (w, h) = s.split_once('x')?; Some((w.parse().ok()?, h.parse().ok()?)) }).unwrap_or((2560, 1400)));

/// The size of the picture for the next opening.
static ASKED: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();

pub struct NoWindow { window: slint::Window, renderer: FemtoVGWGPURenderer, wants: Cell<bool> }
impl NoWindow {
    pub fn new(renderer: FemtoVGWGPURenderer) -> Rc<NoWindow> { Rc::new_cyclic(|w: &Weak<NoWindow>| NoWindow { window: slint::Window::new(w.clone() as Weak<dyn WindowAdapter>), renderer, wants: Cell::new(true) }) }
    #[cfg(test)]
    pub fn draw(&self, to: &wgpu::Texture, size: (u32, u32)) { self.renderer.render_to_texture_view(&to.create_view(&Default::default()), size.0, size.1, wgpu::TextureFormat::Rgba8Unorm).unwrap() }
}
impl WindowAdapter for NoWindow {
    fn window(&self) -> &slint::Window { &self.window }
    fn size(&self) -> slint::PhysicalSize { let (w, h) = ASKED.get().copied().unwrap_or(*SIZE); slint::PhysicalSize::new(w, h) }
    fn renderer(&self) -> &dyn Renderer { &self.renderer }
    fn request_redraw(&self) { self.wants.set(true) }
}
pub type Jobs = Arc<std::sync::Mutex<Vec<Box<dyn FnOnce() + Send>>>>;
struct Loop(Jobs);
impl slint::platform::EventLoopProxy for Loop {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> { Ok(()) }
    fn invoke_from_event_loop(&self, f: Box<dyn FnOnce() + Send>) -> Result<(), slint::EventLoopError> { self.0.lock().unwrap().push(f); Ok(()) }
}
pub struct NoScreen(pub Rc<NoWindow>, pub Jobs);
impl Platform for NoScreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> { Ok(self.0.clone()) }
    fn new_event_loop_proxy(&self) -> Option<Box<dyn slint::platform::EventLoopProxy>> { Some(Box::new(Loop(self.1.clone()))) }
}

/// What the next opening draws first, for `early`: blue, green, red, and one more for each dot. It goes the same way as
/// the window does, with no ages on it, and no small pictures, which the window doesn't have at first either.
pub fn first_picture(size: (u32, u32), scale: f32) -> Result<(Vec<u8>, u64), String> {
    ASKED.set(size).map_err(|_| "it was asked for twice")?;
    let left = save::left();
    let (tree, saved) = window::first();
    if matches!(saved, None | Some(0)) { return Err("there's no saved map".into()) }
    if save::names_held() != 0 { return Err("the saved map's names are held back".into()) }
    let card = Card::open();
    let renderer = FemtoVGWGPURenderer::new(card.instance.clone(), card.device.clone(), card.queue.clone()).map_err(|e| e.to_string())?;
    let win = NoWindow::new(renderer);
    slint::platform::set_platform(Box::new(NoScreen(win.clone(), Default::default()))).map_err(|e| e.to_string())?;
    let finder = Finder::new(&tree);
    let mut app = App::new(Gpu::new(&card.device, &card.queue, (1600, 1000)), tree, finder, HashMap::new(), Arc::new(|| {}));
    app.light = left.as_ref().is_some_and(|l| l.light);
    app.saved = saved;
    app.early();
    let (ui, app) = stage(app);
    ui.window().dispatch_event(W::ScaleFactorChanged { scale_factor: scale });
    ui.window().dispatch_event(W::Resized { size: slint::LogicalSize::new(size.0 as f32 / scale, size.1 as f32 / scale) });
    let put_back = RefCell::new(Some(left));
    let (a, u) = (app.clone(), ui.as_weak());
    ui.window().set_rendering_notifier(move |s, _| if let slint::RenderingState::BeforeRendering = s {
        let ui = u.unwrap();
        let mut a = a.borrow_mut();
        window::fit(&ui, &mut a, size, &put_back);
        a.draw();
        frame(&ui, &a);
    }).map_err(|e| e.to_string())?;
    show(&ui, &app.borrow());
    ui.show().map_err(|e| e.to_string())?;
    let target = card.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("the first picture"), size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, view_formats: &[],
    });
    // What's said about a frame, such as how far in it is, goes on the next one.
    for _ in 0..3 {
        slint::platform::update_timers_and_animations();
        win.renderer.render_to_texture_view(&target.create_view(&Default::default()), size.0, size.1, wgpu::TextureFormat::Rgba8Unorm).map_err(|e| e.to_string())?;
    }
    let mut px = app.borrow().gpu.pixels(&target);
    for p in px.chunks_exact_mut(4) { p.swap(0, 2) }
    let stands = crate::early::print(&ui, &app.borrow());
    Ok((px, stands))
}

struct Quiet { ui: Main, app: Rc<RefCell<App>>, win: Rc<NoWindow>, target: wgpu::Texture, woken: Arc<AtomicBool>, jobs: Jobs }

impl Quiet {
    fn turn(&self) {
        slint::platform::update_timers_and_animations();
        for f in std::mem::take(&mut *self.jobs.lock().unwrap()) { f() }
        if self.app.borrow_mut().hear() { show(&self.ui, &self.app.borrow()); self.win.wants.set(true) }
        if (self.app.borrow().active() && !self.ui.get_library()) | self.woken.swap(false, SeqCst) { self.win.wants.set(true) }
        if !self.win.wants.replace(false) { return }
        self.win.renderer.render_to_texture_view(&self.target.create_view(&Default::default()), SIZE.0, SIZE.1, wgpu::TextureFormat::Rgba8Unorm).unwrap();
        self.app.borrow().gpu.finish();
    }
    /// Until nothing has changed for a while.
    fn settle(&self) {
        let (mut quiet, end) = (Instant::now(), Instant::now() + Duration::from_secs(if self.ui.get_library() { 40 } else { 12 }));
        while (quiet.elapsed() < Duration::from_millis(600) || (self.ui.get_library() && !if self.ui.get_roadmap() { crate::roadmap::ready() } else { crate::library::ready() })) && Instant::now() < end {
            if self.win.wants.get() || (self.app.borrow().active() && !self.ui.get_library()) || self.woken.load(SeqCst) { quiet = Instant::now() }
            self.turn();
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    fn key(&self, k: Key) { for e in [W::KeyPressed { text: k.into() }, W::KeyReleased { text: k.into() }] { self.ui.window().dispatch_event(e) } }
    fn key_with(&self, held: Key, s: &str) { self.ui.window().dispatch_event(W::KeyPressed { text: held.into() }); self.text(s); self.ui.window().dispatch_event(W::KeyReleased { text: held.into() }) }
    fn text(&self, s: &str) { for c in s.chars() { for e in [W::KeyPressed { text: c.into() }, W::KeyReleased { text: c.into() }] { self.ui.window().dispatch_event(e) } } }
}

fn number<T: std::str::FromStr>(v: &str) -> Result<T, String> { v.parse().map_err(|_| format!("{v:?} isn't a number it can use")) }

pub fn run(a: &[String]) {
    let Some(out) = a.first() else { return };
    crate::library::ONLY_LOOK.store(true, SeqCst);
    let steps: Vec<&str> = a[1..].iter().map(String::as_str).collect();
    let mut log = vec![];
    let card = Card::open();
    let renderer = FemtoVGWGPURenderer::new(card.instance.clone(), card.device.clone(), card.queue.clone()).unwrap();
    let win = NoWindow::new(renderer);
    let jobs: Jobs = Default::default();
    slint::platform::set_platform(Box::new(NoScreen(win.clone(), jobs.clone()))).unwrap();
    let woken = Arc::new(AtomicBool::new(false));
    let w = woken.clone();
    let (mut tree, mut at) = window::first();
    let mut trust = Default::default();
    // Show a fabricated feed only over the synthetic screenshot fixture.
    if steps.contains(&"sample-feed") {
        assert!(!steps.contains(&"live") && tree.nodes.iter().all(|n| n.id.starts_with("fixture-")));
        let now = crate::load::now();
        let mut chats = tree.nodes.iter_mut().filter(|n| n.what == crate::tree::What::Chat);
        let question = chats.next().unwrap();
        question.state = crate::tree::State::Waiting;
        question.since = now - 90;
        question.say = format!("Wants to run a command, since {}", crate::load::clock(now - 90));
        let worker = chats.next().unwrap();
        worker.state = crate::tree::State::Working;
        worker.say = "Working".into();
        tree.nodes[0].say = "1 waiting on you, 1 working".into();
        tree.heat();
        at = None;
        trust = crate::load::Trust { live: true, heard: now, ..Default::default() };
    }
    if steps.contains(&"live") {
        let (tx, rx) = mpsc::channel();
        let t = Instant::now();
        window::follow(crate::load::Before::of(&tree), move |n| tx.send(n).is_ok());
        // The first one can come before T3's live feed does.
        let mut n = rx.recv_timeout(Duration::from_secs(90)).expect("a map");
        log.push(format!("first map after {:.1} s", t.elapsed().as_secs_f32()));
        while !n.trust.live && !n.trust.local_only && t.elapsed() < Duration::from_secs(90) { if let Ok(m) = rx.recv_timeout(Duration::from_secs(5)) { n = m } }
        log.push(format!("live: {}, {} things", n.trust.live, n.tree.nodes.len()));
        (tree, at, trust) = (n.tree, None, n.trust);
    }
    let t = Instant::now();
    let finder = Finder::new(&tree);
    let mut app = App::new(Gpu::new(&card.device, &card.queue, (SIZE.0 - 244, SIZE.1)), tree, finder, HashMap::new(), Arc::new(move || w.store(true, SeqCst)));
    log.push(format!("laid out in {:.0} ms, {} cards shown", t.elapsed().as_secs_f32() * 1e3, app.tree.shown.len()));
    (app.saved, app.trust) = (at, trust);
    let target = card.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("instead of the window"), size: wgpu::Extent3d { width: SIZE.0, height: SIZE.1, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, view_formats: &[],
    });
    let (ui, app) = stage(app);
    let scale = std::env::var("PC_MAP_SCALE").ok().and_then(|s| s.parse::<f32>().ok())
        .filter(|v| (0.5..=4.).contains(v)).unwrap_or(1.);
    ui.window().dispatch_event(W::ScaleFactorChanged { scale_factor: scale });
    ui.window().dispatch_event(W::Resized { size: slint::LogicalSize::new(SIZE.0 as f32 / scale, SIZE.1 as f32 / scale) });
    let (b, u) = (app.clone(), ui.as_weak());
    ui.window().set_rendering_notifier(move |s, _| if let slint::RenderingState::BeforeRendering = s { let ui = u.unwrap(); crate::library::sized(&ui); crate::roadmap::sized(&ui); let mut a = b.borrow_mut(); a.tick(); if ui.get_library() { return } a.draw(); frame(&ui, &a); }).unwrap();
    ui.show().unwrap();
    let side = (ui.get_side() * scale).round() as u32;
    {
        let mut a = app.borrow_mut();
        a.set_scale(scale);
        a.resize(SIZE.0 - side, SIZE.1);
        ui.set_canvas(slint::Image::try_from(a.gpu.canvas.clone()).unwrap());
    }
    log.push(format!("scale {scale}, sidebar {side} px, canvas {} x {}", SIZE.0 - side, SIZE.1));
    show(&ui, &app.borrow());
    let q = Quiet { ui, app, win, target, woken, jobs };
    q.settle();
    for s in steps {
        let mid = q.app.borrow().middle();
        let (step, value) = s.split_once('=').unwrap_or((s, ""));
        if matches!(step, "live" | "sample-feed") { continue }
        // A step that can't be done is said in the log, and the next one still runs.
        let did = (|| { match (step, value) {
            ("home", _) => q.key(Key::Home),
            ("moving", _) => q.text("m"),
            ("theme", _) => q.text("t"),
            ("laptop", _) => q.text("l"),
            ("happening", _) => q.text("h"),
            // The Library's: open it, go to one of its pages, and use what's on them.
            ("library", _) => { let t = Instant::now(); crate::library::switch(&q.ui, true); q.win.wants.set(true); q.turn(); log.push(format!("library drawn in {:.1} ms", t.elapsed().as_secs_f32() * 1e3)) }
            ("map", _) => crate::library::switch(&q.ui, false),
            #[cfg(test)]
            ("tap", xy) => {
                let (x, y) = xy.split_once(',').ok_or("expected x,y")?;
                let position = slint::LogicalPosition::new(number(x)?, number(y)?);
                let button = slint::platform::PointerEventButton::Left;
                for e in [W::PointerPressed { position, button }, W::PointerReleased { position, button }] {
                    q.ui.window().dispatch_event(e);
                }
            }
            #[cfg(any(test, debug_assertions))]
            ("expect-local", _) => {
                let app = q.app.borrow();
                assert!(app.trust.local_only && !app.trust.live && !app.trust.no_privacy);
                assert!(q.ui.get_standing_good(), "{}", q.ui.get_standing());
            }
            ("expect-folder", expected) => {
                assert!(q.app.borrow().tree.nodes.iter().any(|n| n.name.as_str() == expected));
            }
            ("expect-documents", expected) => {
                assert!(q.ui.get_library() && !q.ui.get_roadmap() && crate::library::ready());
                let books = q.ui.global::<crate::Books>();
                assert_eq!(books.get_total().as_str(), expected, "{}", books.get_index_line());
            }
            ("expect-planner", _) => {
                assert!(q.ui.get_roadmap() && crate::roadmap::ready());
                let road = q.ui.global::<crate::Road>();
                assert!(road.get_local_plan() && !road.get_plan_day().is_empty());
            }
            ("expect-grid", expected) => {
                use slint::Model;
                let road = q.ui.global::<crate::Road>();
                assert!(q.ui.get_roadmap() && crate::roadmap::ready() && road.get_can_calendar() && road.get_calendar());
                assert!(road.get_local_plan() && road.get_none().is_empty() && !road.get_read_bad());
                let days = road.get_days();
                if expected == "month" {
                    assert_eq!(road.get_range(), 0);
                    assert!(matches!(days.row_count(), 28 | 35 | 42));
                } else { assert_eq!(days.row_count(), number::<usize>(expected)?); }
                assert!(days.iter().all(|cell| cell.w > 0. && cell.h > 0.));
                assert_eq!(road.get_events().row_count(), 0);
                if road.get_range() != 0 { assert!(road.get_hours().row_count() > 0); }
            }
            #[cfg(debug_assertions)]
            ("fixture-add", _) => {
                // The debug harness may only create a plan in its own new, empty folder.
                let home = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
                assert_eq!(std::env::current_dir().unwrap().canonicalize().unwrap(), home.canonicalize().unwrap());
                assert!(home.file_name().unwrap().to_string_lossy().starts_with("map-fixture-"));
                assert_eq!(std::env::var_os("LOCALAPPDATA").unwrap(), home.join("AppData").join("Local").as_os_str());
                assert!(std::env::var_os("PC_MAP_ROADMAP").is_none());
                assert!(!home.join("AppData/Local/Rocker Map/roadmap.json").exists());
                let road = q.ui.global::<crate::Road>();
                assert_eq!(road.get_dialog().as_str(), "Add a plan");
                road.invoke_add_plan("Cover review".into(), road.get_plan_day(), "14:30".into(), "Studio".into());
                q.settle();
                assert!(road.get_plan_error().is_empty() && road.get_dialog().is_empty() && !road.get_saving_plan());
            }
            ("expect-review", _) => {
                use slint::Model;
                let road = q.ui.global::<crate::Road>();
                assert!(road.get_calendar() && road.get_can_calendar() && road.get_none().is_empty());
                assert_eq!(road.get_events().row_count(), 1);
                let event = road.get_events().row_data(0).unwrap();
                assert!(event.code.ends_with("/local:1") && event.time == "14:30" && event.w > 0. && event.h > 0.);
                assert!(event.tip.contains("Cover review") || event.text.contains("Cover review"));
            }
            ("expect-page", expected) => {
                let page = if q.ui.get_roadmap() {
                    if q.ui.global::<crate::Road>().get_calendar() { "calendar" } else { "roadmap" }
                } else if q.ui.get_library() { "library" } else { "map" };
                assert_eq!(page, expected);
            }
            ("launch", page) => window::switch(&q.ui, match page {
                "roadmap" => crate::ready::Page::Roadmap, "calendar" => crate::ready::Page::Calendar,
                "library" => crate::ready::Page::Library, "map" => crate::ready::Page::Map,
                _ => return Err(format!("unknown view {page}")),
            }),
            // The Roadmap's: open it, press anything on it by its name, use a key, or put it in the light.
            ("roadmap", _) => { let t = Instant::now(); crate::roadmap::open(); q.win.wants.set(true); q.turn(); log.push(format!("roadmap drawn in {:.1} ms", t.elapsed().as_secs_f32() * 1e3)) }
            ("road", v) => { let t = Instant::now(); q.ui.global::<crate::Road>().invoke_run(v.into()); q.win.wants.set(true); q.turn(); log.push(format!("{v}: {:.1} ms", t.elapsed().as_secs_f32() * 1e3)) }
            ("road-menu", v) => q.ui.global::<crate::Road>().invoke_menu(v.into(), 900., 120.),
            ("road-light", _) => q.ui.invoke_theme(),
            ("ctrl", v) => { q.key_with(Key::Control, v) }
            ("page", v) => q.ui.global::<crate::Books>().invoke_go(number(v)?),
            ("private", _) => q.ui.global::<crate::Books>().invoke_place(6, 2),
            ("by", v) => q.ui.global::<crate::Books>().invoke_pick_by(number(v)?),
            ("kind", v) => q.ui.global::<crate::Books>().invoke_pick_kind(number(v)?),
            ("span", v) => q.ui.global::<crate::Books>().invoke_pick_span(number(v)?),
            ("tab", v) => q.ui.global::<crate::Books>().invoke_pick_used_tab(number(v)?),
            ("do", v) => q.ui.global::<crate::Books>().invoke_act(v.into()),
            ("type", v) => { q.text("/"); q.settle(); q.text(v) }
            ("up", _) => q.key(Key::UpArrow),
            ("pagedown", _) => q.key(Key::PageDown),
            ("tick", v) => { let t = Instant::now(); q.win.wants.set(true); q.settle(); log.push(format!("{v}: {:.1} ms", t.elapsed().as_secs_f32() * 1e3)) }
            ("enter", _) => q.key(Key::Return),
            ("pick", id) => {
                let mut a = q.app.borrow_mut();
                let i = a.tree.find(crate::tree::key(id)).filter(|i| &*a.tree.nodes[*i as usize].id == id).ok_or("no such card")?;
                a.go_to(i);
            }
            ("double", _) => {
                let w = q.ui.window();
                let position = slint::LogicalPosition::new(q.ui.get_side() + mid.x / w.scale_factor(), mid.y / w.scale_factor());
                let button = slint::platform::PointerEventButton::Left;
                for _ in 0..2 {
                    w.dispatch_event(W::PointerPressed { position, button });
                    w.dispatch_event(W::PointerReleased { position, button });
                }
            }
            ("esc", _) => q.key(Key::Escape),
            ("down", _) => q.key(Key::DownArrow),
            ("space", _) => q.text(" "),
            ("next", _) => q.text("n"),
            ("find", v) => { q.app.borrow_mut().look_for(); show(&q.ui, &q.app.borrow()); q.text(v) }
            ("zoom", v) => { let mut a = q.app.borrow_mut(); let p = a.hand.cam.to_world(mid); a.look_at(p, number(v)?) }
            ("on", v) => { let mut a = q.app.borrow_mut(); let i = a.finder.find(v).first().copied().ok_or("nothing has that name")?; a.go_to(i) }
            ("fold", _) => { let mut a = q.app.borrow_mut(); let i = a.picked.ok_or("nothing picked")?; a.toggle(i) }
            ("visit", v) => { let mut a = q.app.borrow_mut(); let i = a.finder.find(v).first().copied().ok_or("nothing has that name")?; a.visit(i) }
            ("hover", _) => q.app.borrow_mut().hover(Some(mid)),
            ("open?", _) => { let a = q.app.borrow(); let i = a.picked.ok_or("nothing picked")?; log.push(format!("can: {:?}, at {:?}", a.acts(i), a.tree.nodes[i as usize].path)) }
            ("menu", _) => { let mut a = q.app.borrow_mut(); a.open_menu(Point::new(mid.x, mid.y)); }
            ("wait", v) => std::thread::sleep(Duration::try_from_secs_f32(if v.is_empty() { 1. } else { number(v)? }).map_err(|_| "no such time")?),
            ("save", v) => { std::fs::File::create(v).map_err(|e| e.to_string())?; q.settle(); q.app.borrow().gpu.save(&q.target, std::path::Path::new(v)) }
            (k, _) => return Err(format!("no such step: {k}")),
        } Ok(()) })();
        if let Err(why) = did { log.push(format!("skipped {s}: {why}")) }
        if step.starts_with("expect-") { continue }
        show(&q.ui, &q.app.borrow());
        q.win.wants.set(true);
        q.settle();
    }
    let a = q.app.borrow();
    a.gpu.save(&q.target, std::path::Path::new(out));
    log.push(format!("zoom {:.3}, {} of {} cards on screen, built in {:.0} us, memory {:.0} MB, {:.0} ms since the start", a.last.zoom, a.last.cards, a.tree.shown.len(), a.last.build_us, pc::memory().1, pc::age()));
    { let b = q.ui.global::<crate::Books>(); log.push(format!("library: page {}, chat to open {}, on the map {}, written by: {}, note: {}", b.get_page(), b.get_has_chat(), b.get_on_map(), b.get_made_in(), b.get_note())) }
    log.push(format!("said: {:?}, menu: {:?}", a.steer.said, a.steer.menu.as_ref().map(|m| m.items.clone())));
    save::note(&log.join(" | "));
    log.push("picture complete".into());
    let _ = std::fs::write(format!("{out}.txt"), log.join("\n"));
    // In the isolated picture test let the test harness report completion.
    #[cfg(not(test))]
    crate::early::end()
}


/// Run this test on its own. The off-screen Slint platform is process-wide.
#[test]
#[ignore = "needs a graphics adapter and a private Slint event loop"]
fn waiting_only_for_a_live_blocking_chat() {
    use slint::Model;
    use crate::load::{Before, grow, trust};
    use crate::tree::key;
    use collect::{Fact, Map, Source, Thing};
    let time = crate::load::now();
    let thing = |id: &str, parent: &str, kind, state| Thing {
        id: id.into(), parent: (!parent.is_empty()).then(|| parent.into()), kind,
        state, name: id.into(), proof: "sample", source: "fixture".into(), time, facts: vec![],
    };
    let mut map = Map {
        version: 1, time, privacy_digest: None,
        sources: [("shell".into(), Source { record: "fixture".into(), time, checked: time, ttl: 30, status: "ok", reason: None })].into(),
        things: vec![thing("pc", "", "pc", "snapshot"), thing("projects", "pc", "area", "area"),
            thing("Garden", "projects", "project", "unknown"),
            thing("chat:demo:question", "Garden", "chat", "waiting on him"),
            thing("chat:demo:helpers", "Garden", "chat", "waiting"),
            thing("chat:demo:message", "Garden", "chat", "running")].into(),
        links: Default::default(), counts: Default::default(), homes: Default::default(), paths: Default::default(),
    };
    let fact = |key: &str, value| Fact { key: key.into(), value, source: "fixture".into(), time, reason: None };
    map.things[3].facts = vec![fact("blocking_request", true.into()), fact("request_kind", "command".into()), fact("waiting_since", (time-90).into())];
    map.things[5].facts.push(fact("asked_you", true.into()));
    let mut before = Before::default();
    let tree = grow(&map, &mut before);
    let card = Card::open();
    let renderer = FemtoVGWGPURenderer::new(card.instance.clone(), card.device.clone(), card.queue.clone()).unwrap();
    let win = Rc::new_cyclic(|w: &Weak<NoWindow>| NoWindow { window: slint::Window::new(w.clone() as Weak<dyn WindowAdapter>), renderer, wants: Cell::new(true) });
    let callbacks = Jobs::default();
    slint::platform::set_platform(Box::new(NoScreen(win, callbacks.clone()))).unwrap();
    let finder = Finder::new(&tree);
    let mut app = App::new(Gpu::new(&card.device, &card.queue, (1040, 800)), tree, finder, [(key("Garden"), false)].into(), Arc::new(|| {}));
    app.trust = trust(&map);
    let (ui, app) = stage(app);
    show(&ui, &app.borrow());
    frame(&ui, &app.borrow());
    assert_eq!(ui.get_steps().row_count(), 0, "the overview points at no chat");
    assert!(!ui.get_can_back());
    let mid = app.borrow().middle();
    let start = app.borrow().hand.to;
    for (closer, factor) in [(true, 1.25), (true, 1.5625), (false, 1.25), (false, 1.)] {
        // Reverse once the two quick zoom-ins are visible. An earlier
        // reversal intentionally discards the distance still to travel.
        if factor == 1.25 && !closer {
            let mut a = app.borrow_mut();
            let end = a.now + 250.;
            a.hand.go(end);
        }
        ui.invoke_zoom_by(closer);
        let to = app.borrow().hand.to;
        assert!((to.zoom() - start.zoom() * factor).abs() < 0.0001);
        let at = to.to_screen(start.to_world(mid));
        assert!((at.x - mid.x).hypot(at.y - mid.y) < 0.01);
    }
    assert_eq!(ui.get_waiting(), 1);
    assert_eq!(ui.get_waiting_text(), "Someone is waiting");
    let who = app.borrow().tree.find(key("chat:demo:question")).unwrap();
    assert!(!app.borrow().tree.shown.contains(&who));
    ui.invoke_next();
    assert_eq!(app.borrow().picked, Some(who));
    frame(&ui, &app.borrow());
    let path = ui.get_steps();
    assert_eq!(path.row_data(path.row_count() - 1).unwrap().n, who as i32);
    assert!(ui.get_can_back());
    ui.invoke_back();
    assert_eq!(app.borrow().picked, None);
    ui.invoke_next();
    assert_eq!(app.borrow().picked, Some(who));
    assert!(app.borrow().tree.shown.contains(&who));
    assert_eq!(app.borrow().tree.nodes[who as usize].say, format!("Wants to run a command, since {}", crate::load::clock(time-90)));
    for (status, state, count) in [("unknown", "waiting on him", 0), ("ok", "waiting on him", 1), ("ok", "idle", 0)] {
        map.sources.get_mut("shell").unwrap().status = status;
        map.things[3].state = state;
        if state == "idle" { map.things[3].facts.clear() }
        let tree = grow(&map, &mut before);
        let finder = Finder::new(&tree);
        app.borrow_mut().arrive(tree, finder, trust(&map));
        show(&ui, &app.borrow());
        assert_eq!(ui.get_known(), status == "ok");
        assert_eq!(ui.get_waiting(), count);
        assert_eq!(ui.get_waiting_text() == "Someone is waiting", count == 1);
    }
    // An unreadable store may delay the incoming file list briefly. A missing one must not.
    let question = key("chat:demo:question");
    let root = std::env::temp_dir().join(format!("pc-map-grace-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let records = root.join("statev2.sqlite");
    let file = root.join("new.txt");
    std::fs::write(&file, "New file").unwrap();
    let mut failures = Vec::new();
    for case in ["missing", "locked past limit", "free before limit", "free after limit"] {
        let present = case != "missing";
        let mut lock = present.then(|| {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new().create(true).write(true).truncate(true).share_mode(0).open(&records).unwrap()
        });
        let limit = Duration::from_millis(200);
        let saved = grow(&map, &mut before);
        let finder = Finder::new(&saved);
        app.borrow_mut().arrive(saved, finder, crate::load::Trust::default());
        app.borrow_mut().saved = Some(time - 180);
        for ms in [0, 10, 200, 210] {
            if ms == 200 {
                std::thread::sleep(limit + Duration::from_millis(25));
                slint::platform::update_timers_and_animations();
                assert!(app.borrow().saved.is_none(), "wait ended without another read in {case}");
            }
            let free = case == "free before limit" && ms >= 10 || case == "free after limit" && ms >= 210;
            if free { drop(lock.take()) }
            let unreadable = std::fs::File::open(&records).is_err();
            assert_eq!(unreadable, !free);
            let mut status = crate::load::Trust { live: free, no_records: unreadable, keep_saved: unreadable, ..Default::default() };
            let mut incoming = if free { grow(&map, &mut before) } else {
                let mut t = crate::tree::Tree::default();
                t.add(crate::tree::NONE, "pc", crate::tree::What::Pc, crate::tree::Kind::Pc, "PC".into(), 0.);
                t
            };
            incoming.add(0, "new", crate::tree::What::File, crate::tree::Kind::File, file.file_name().unwrap().to_string_lossy().into_owned(), 0.);
            let finder = Finder::new(&incoming);
            window::check_store(&mut status, &records);
            window::receive(&ui, &app, window::News { tree: incoming, finder, trust: status, read_at: Instant::now() }, limit);
            show(&ui, &app.borrow());
            let holding = present && !free && ms < 200;
            let a = app.borrow();
            if a.saved.is_some() != holding || a.tree.find(question).is_some() != (holding || free)
                || a.tree.find(key("new")).is_some() == holding || ui.get_known() != free
                || holding && !ui.get_standing().contains("min old")
                || !holding && !free && !ui.get_standing().contains("F5 to retry") {
                failures.push((case, ms));
            }
        }
    }
    std::fs::remove_dir_all(root).unwrap();
    assert!(failures.is_empty(), "incorrect saved view at {failures:?}");
    // Keep the same identity and timestamp. A pending picture completion,
    // selection, search and peek must all lose the old data on this update.
    map.things[3].name = "Orchid".into();
    let tree = grow(&map, &mut before);
    let id = key("chat:demo:question");
    let finder = Finder::new(&tree);
    {
        let mut a = app.borrow_mut();
        a.arrive(tree, finder, trust(&map));
        let i = a.tree.find(id).unwrap();
        a.go_to(i);
        a.look_for();
        a.typed("Orchid");
        a.steer.peek = Some(id);
    }
    show(&ui, &app.borrow());
    assert_eq!(ui.get_hits().row_count(), 1);
    assert_eq!(ui.get_peek_name(), "Orchid");
    let late = crate::peek::pending_picture(id);
    let history = app.borrow().place();
    let mut tree = grow(&map, &mut before);
    let i = tree.find(id).unwrap() as usize;
    let fingerprint = window::same(&tree);
    tree.nodes[i].hidden = true;
    assert_ne!(fingerprint, window::same(&tree));
    tree.nodes[i].name = "Private chat".into();
    let finder = Finder::new(&tree);
    assert!(finder.find("Orchid").is_empty());
    app.borrow_mut().arrive(tree, finder, trust(&map));
    show(&ui, &app.borrow());
    assert!(app.borrow().picked.is_none());
    assert!(!ui.get_peeking());
    assert_eq!(ui.get_peek_name(), "");
    assert_eq!(ui.get_query(), "");
    assert_eq!(ui.get_hits().row_count(), 0);
    app.borrow_mut().restore(history, false);
    assert!(app.borrow().picked.is_none() && app.borrow().steer.peek.is_none());
    assert!(app.borrow().steer.typed.is_empty());
    app.borrow_mut().steer.peek = Some(id);
    show(&ui, &app.borrow());
    late(&ui);
    assert!(!ui.get_peek_pictured());
    assert_ne!(ui.get_peek_name(), "Orchid");

    // A finished job that's another search hit mustn't erase the search.
    let mut jobs = map.clone();
    let mut job = thing("job:sample", "Garden", "job", "running");
    job.name = "Orchid job".into();
    jobs.things.push(job);
    {
        let mut a = app.borrow_mut();
        let tree = grow(&jobs, &mut before);
        let finder = Finder::new(&tree);
        a.arrive(tree, finder, crate::load::Trust::default());
        a.look_for();
        a.typed("Orchid");
        let who = a.tree.find(id).unwrap();
        assert_eq!(a.steer.hits.len(), 2);
        a.steer.hit = a.steer.hits.iter().position(|n| *n == who).unwrap();
        let tree = grow(&map, &mut before);
        let finder = Finder::new(&tree);
        a.arrive(tree, finder, crate::load::Trust::default());
        assert_eq!(a.steer.typed, "Orchid");
        assert_eq!(a.steer.hits[a.steer.hit], a.tree.find(id).unwrap());
    }

    // A failed read under different rules removes the entire chat, including
    // its search, open preview and the old route reached with Back.
    let tree = grow(&map, &mut before);
    let finder = Finder::new(&tree);
    {
        let mut a = app.borrow_mut();
        a.arrive(tree, finder, trust(&map));
        let i = a.tree.find(id).unwrap();
        a.go_to(i);
        a.look_for();
        a.typed("Orchid");
        a.steer.peek = Some(id);
        a.go_to(i);
        a.steer.peek = Some(id);
    }
    let mut missing = map.clone();
    missing.things.remove(3);
    let tree = grow(&missing, &mut before);
    let finder = Finder::new(&tree);
    assert!(finder.find("Orchid").is_empty());
    app.borrow_mut().arrive(tree, finder, crate::load::Trust { no_privacy: true, no_records: true, ..Default::default() });
    for back in [false, true] {
        if back { ui.invoke_back() }
        show(&ui, &app.borrow());
        frame(&ui, &app.borrow());
        assert!(!ui.get_peeking() && app.borrow().picked.is_none());
        assert_eq!(ui.get_peek_name(), "");
        assert_eq!(ui.get_query(), "");
        assert_eq!(ui.get_hits().row_count(), 0);
        assert!(app.borrow().tree.find(id).is_none());
        assert!(ui.get_standing().contains("privacy settings"));
    }

    // A shelf used to change the page under a second click. Exercise the
    // actual Slint targets on the map, including while its camera is moving.
    map.things[3].state = "waiting on him";
    map.things[3].facts = vec![fact("blocking_request", true.into()), fact("request_kind", "command".into())];
    map.things[5].facts.clear();
    let tree = grow(&map, &mut before);
    let garden = tree.find(key("Garden")).unwrap();
    let question = tree.find(id).unwrap();
    let working = tree.find(key("chat:demo:message")).unwrap();
    let finder = Finder::new(&tree);
    {
        let mut a = app.borrow_mut();
        a.steer = Default::default();
        a.arrive(tree, finder, trust(&map));
        a.pick(None);
        a.at_work = vec![working];
        a.hand = crate::hand::Hand::new(a.whole());
    }
    ui.window().dispatch_event(W::ScaleFactorChanged { scale_factor: 1. });
    ui.window().dispatch_event(W::Resized { size: slint::LogicalSize::new(1284., 800.) });
    ui.show().unwrap();
    show(&ui, &app.borrow());
    let press = |x, y| {
        let position = slint::LogicalPosition::new(x, y);
        let button = slint::platform::PointerEventButton::Left;
        ui.window().dispatch_event(W::PointerMoved { position });
        ui.window().dispatch_event(W::PointerPressed { position, button });
        ui.window().dispatch_event(W::PointerReleased { position, button });
        slint::platform::update_timers_and_animations();
    };
    let side=ui.get_side();
    let initial_rows=ui.get_lines().row_count();
    press(side-26., ui.window().size().height as f32-18.);
    assert!(ui.get_groups_closed() && ui.get_lines().row_count()<initial_rows);
    press(side-26., ui.window().size().height as f32-18.);
    assert!(!ui.get_groups_closed());
    assert_eq!(ui.get_lines().row_count(),initial_rows);
    let next_waiting=side/2.-16.;
    let next_working=side-24.;
    let first_project=311.;
    for ms in [120, 250] {
        for (x, y, want) in [(next_waiting,201.,question), (next_working,201.,working), (62.,first_project,garden)] {
            press(x, y);
            assert_eq!(app.borrow().picked, Some(want), "first at {x} {y}");
            std::thread::sleep(Duration::from_millis(ms));
            app.borrow_mut().draw();
            press(x, y);
            assert_eq!(app.borrow().picked, Some(want), "second at {x} {y} after {ms}");
        }
        for (x, factor) in [(side+117., 1.25), (side+117., 1.25), (side+33., 0.8), (side+33., 0.8)] {
            let z = app.borrow().hand.cam.zoom();
            press(x, ui.window().size().height as f32 - 33.);
            assert!((app.borrow().hand.to.zoom() - z * factor).abs() < 0.0001, "at {x}");
            app.borrow_mut().now += 250.;
            app.borrow_mut().draw();
            std::thread::sleep(Duration::from_millis(ms));
        }
        press(next_waiting, 201.);
        press(next_working, 201.);
        for want in [question, garden] {
            press(side+30., 26.);
            assert_eq!(app.borrow().picked, Some(want), "back");
            std::thread::sleep(Duration::from_millis(ms));
        }
    }
    assert!(ui.get_can_ahead());
    press(side+66., 26.);
    assert_eq!(app.borrow().picked, Some(question), "Forward restores the chat");
    press(side+30., 26.);
    assert_eq!(app.borrow().picked, Some(garden), "Back after Forward");
    let width = ui.window().size().width as f32;
    for ms in [110, 250] {
        let selected = app.borrow().picked;
        assert!(selected.is_some());
        let pause = || std::thread::sleep(Duration::from_millis(ms));
        press(side+156., ui.window().size().height as f32-33.);
        pause();
        press(side+156., ui.window().size().height as f32-33.);
        assert_eq!(app.borrow().picked, None, "Show everything should stay on");
        press(side+156., ui.window().size().height as f32-33.);
        assert_eq!(app.borrow().picked, selected);
        press(width - 90., 27.);
        pause();
        press(width - 90., 27.);
        assert!(ui.get_finding(), "Find anything should stay on");
        press(width - 90., 27.);
        assert!(!ui.get_finding());
    }
    // Real Slint targets on the synthetic window, including a return by keyboard.
    let type_key = |text: slint::SharedString| {
        ui.window().dispatch_event(W::KeyPressed { text: text.clone() });
        ui.window().dispatch_event(W::KeyReleased { text });
    };
    for shortcut in ["f", "k"] {
        press(82., 159.); // Filter projects or files has focus.
        ui.window().dispatch_event(W::KeyPressed { text: Key::Control.into() });
        type_key(shortcut.into());
        ui.window().dispatch_event(W::KeyReleased { text: Key::Control.into() });
        assert!(ui.get_finding(), "Ctrl {shortcut} opens Find anything");
        type_key(Key::Escape.into());
        assert!(!ui.get_finding());
    }
    press(width-56., ui.window().size().height as f32 - 32.);
    assert!(ui.get_moving());
    type_key("m".into());
    assert!(!ui.get_moving());
    press(width - 26., 26.);
    assert!(ui.get_light());
    assert!(ui.global::<crate::Books>().get_light(), "the Library hasn't been opened, and it's light too");
    type_key("t".into());
    assert!(!ui.get_light() && !ui.global::<crate::Books>().get_light());
    press(48., 28.);
    assert!(!ui.get_laptop(), "opening the picker must not change computers");
    press(48., 88.);
    assert!(ui.get_laptop());
    assert_eq!(ui.get_copy_age(), "No laptop copy");
    press(48., 28.);
    press(48., 62.);
    assert!(!ui.get_laptop());
    type_key("l".into());
    assert!(ui.get_laptop());
    type_key("l".into());
    assert!(!ui.get_laptop());
    app.borrow_mut().trust.schedule = Some(false);
    press(74., 110.);
    assert!(ui.get_happening());
    assert_eq!(ui.get_schedule_note(), "Couldn’t read scheduled jobs");
    assert_eq!(ui.get_activities().row_data(0).unwrap().n, question as i32);
    press(side+163., 124.);
    assert!(!ui.get_happening());
    assert_eq!(app.borrow().picked, Some(question));
    type_key("h".into());
    assert!(ui.get_happening());
    type_key(Key::DownArrow.into());
    type_key(Key::Return.into());
    assert!(!ui.get_happening());
    assert_eq!(app.borrow().picked, Some(working));
    // A historical block may point to a folded or already quiet chat. Clicking
    // it visits that chat, even if its project has other live cards.
    {
        let mut a = app.borrow_mut();
        a.trust.schedule = Some(true);
        a.steer.day = Some(Arc::new(crate::day::Day {
            start: time-3600, spans: vec![crate::day::Span { chat: key("chat:demo:helpers"), from: time-2400, until: Some(time-1200) }]
        }));
    }
    type_key("h".into());
    assert!(ui.get_chart_height() > 0.);
    let span = ui.get_activities().iter().find(|r| r.group == 4).unwrap();
    assert_eq!(app.borrow().tree.nodes[span.n as usize].key, key("chat:demo:helpers"));
    press(side + 22. + span.x_pos + 20., 56. + 78. + span.y_pos + 20.);
    assert!(!ui.get_happening());
    assert_eq!(app.borrow().picked, Some(span.n as u32));
    app.borrow_mut().steer.day = None;
    use crate::tree::{Tree, What, Kind, NONE};
    let fresh = |names: &[&str], hide: bool| {
        let mut t = Tree::default();
        let pc = t.add(NONE, "pc", What::Pc, Kind::Pc, "This PC".into(), 0.);
        let area = t.add(pc, "projects", What::Area, Kind::Area, "Projects".into(), 0.);
        for name in names {
            let project = t.add(area, name, What::Project, Kind::Project, name.to_string(), 1.);
            let chat = t.add(project, &format!("chat:demo:{name}"), What::Chat, Kind::Chat, format!("{name} chat"), 1.);
            // Guarantee the first row changes on swap even when the list is sorted.
            t.nodes[project as usize].time = if *name == names[0] {2} else {1};
            t.nodes[chat as usize].hidden = hide && *name == "One";
            t.nodes[project as usize].hidden = hide && *name == "One";
        }
        for n in &mut t.nodes { n.usual = true; n.when = if names[0] == "One" { "now" } else { "1 min" }.into() }
        t.heat();
        let finder = Finder::new(&t);
        app.borrow_mut().arrive(t, finder, trust(&map));
        show(&ui, &app.borrow());
    };
    let mut errors = vec![];
    for case in ["swap", "remove", "hide", "different", "shift", "later"] {
        app.borrow_mut().steer = Default::default();
        let other = match case {
            "remove" => &["Two"][..],
            "different" => &["One", "Two"][..],
            _ => &["Two", "One"][..],
        };
        fresh(&["One", "Two"], false);
        press(62., first_project);
        let picked = || { let a = app.borrow(); a.picked.map(|i| a.tree.nodes[i as usize].key) };
        assert_eq!(picked(), Some(key("One")));
        fresh(other, case == "hide");
        // SAFETY: only read the user's double-click interval.
        let late_ms = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as u64 + 50;
        if case == "later" { std::thread::sleep(Duration::from_millis(late_ms)) }
        press(if case == "shift" { 64. } else { 62. }, if case == "different" { first_project+34. } else { first_project });
        let expected = match case { "swap" | "shift" => Some(key("One")), "different" | "later" => Some(key("Two")), _ => None };
        if picked() != expected { errors.push(format!("side {case}")) }
        // Start the map-card double-click check without the narrow-window pair
        // view left active by the sidebar press above, so both chats are shown.
        app.borrow_mut().steer = Default::default();
        fresh(&["One", "Two"], false);
        let centre = |name: &str| {
            let mut a = app.borrow_mut();
            let i = a.tree.find(key(&format!("chat:demo:{name}"))).unwrap();
            let r = a.tree.nodes[i as usize].r;
            let p = Point::new(r.x + r.w / 2., r.y + r.h / 2.);
            a.hand = crate::hand::Hand::new(crate::Camera::default());
            assert_eq!(a.under(p), Some(i));
            p
        };
        let first = centre("One");
        app.borrow_mut().steer.opened.clear();
        app.borrow_mut().click(first);
        fresh(other, case == "hide");
        let second = centre("Two");
        let mut a = app.borrow_mut();
        // Put the second card under the original pointer, except for two
        // distinct single presses, where the user moved to the other card.
        let pointer = match case { "different" => Point::new(first.x + 90., first.y), "shift" => Point::new(first.x + 2., first.y), _ => first };
        a.hand = crate::hand::Hand::new(crate::Camera::unsnapped(Point::new(second.x - pointer.x, second.y - pointer.y), 1.));
        a.now += if case == "later" { late_ms as f64 } else { 120. };
        a.click(pointer);
        let want = if matches!(case, "swap" | "shift") { vec![key("chat:demo:One")] } else { vec![] };
        if a.steer.opened != want { errors.push(format!("card {case}")) }
        if matches!(case, "different" | "later") && a.picked != a.tree.find(key("chat:demo:Two")) { errors.push("wrong single pick".into()) }
    }
    assert!(errors.is_empty(), "{errors:?}");
    // An older-chats pill acts once for a double-click, then folds on a later single press.
    {
        let mut t = Tree::default();
        let pc = t.add(NONE, "pc", What::Pc, Kind::Pc, "PC".into(), 0.);
        t.nodes[pc as usize].usual = true;
        let list = t.add(pc, "earlier", What::List, Kind::More, "2 older chats".into(), 0.);
        for s in ["first", "second"] { t.add(list, s, What::Chat, Kind::Chat, s.into(), 0.); }
        t.heat();
        let mut a = app.borrow_mut();
        a.steer = Default::default();
        let finder = Finder::new(&t);
        a.arrive(t, finder, trust(&map));
        a.hand = crate::hand::Hand::new(crate::Camera::default());
        let r = a.tree.nodes[list as usize].r;
        let p = Point::new(r.x + r.w / 2., r.y + r.h / 2.);
        assert_eq!(a.under(p), Some(list));
        a.click(p);
        assert!(a.tree.nodes[list as usize].open);
        a.now += 110.;
        a.click(p);
        assert!(a.tree.nodes[list as usize].open);
        // SAFETY: reads only the system double-click interval.
        a.now += unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as f64 + 50.;
        a.click(p);
        assert!(!a.tree.nodes[list as usize].open);
    }
    for remove in [false, true] {
        fresh(&["One", "Two"], false);
        let wanted = key("chat:demo:One");
        let index = {
            let mut a = app.borrow_mut();
            a.look_for();
            a.typed("chat");
            a.steer.hits.iter().position(|i| a.tree.nodes[*i as usize].key == wanted).unwrap()
        };
        ui.invoke_press_hit(index as i32);
        if remove { fresh(&["Two"], false) } else { fresh(&["Two", "One"], false) }
        ui.invoke_take_hit();
        let a = app.borrow();
        if remove {
            assert!(a.steer.finding, "no jump to a replacement result");
        } else {
            assert_eq!(a.picked, a.tree.find(wanted));
        }
    }

    // An Open chip belongs only to the stationary card the pointer entered.
    for action in ["fold", "jump", "activity", "filter", "library", "fit", "sidebar"] {
        app.borrow_mut().steer = Default::default();
        fresh(&["One", "Two"], false);
        let (project, other, center) = {
            let mut a = app.borrow_mut();
            // Each case starts on the same expanded, stationary map.
            a.fold(|over| Rc::make_mut(over).clear(), None);
            let project = a.tree.find(key("One")).unwrap();
            let other = a.tree.find(key("Two")).unwrap();
            let i = a.tree.find(key("chat:demo:One")).unwrap();
            let r = a.tree.nodes[i as usize].r;
            let center = Point::new(380., 320.);
            a.hand = crate::hand::Hand::new(crate::Camera::unsnapped(
                Point::new(r.x + r.w / 2. - center.x, r.y + r.h / 2. - center.y), 1.));
            assert_eq!(a.under(center), Some(i), "hover target before {action}");
            (project, other, center)
        };
        ui.invoke_hover(center.x, center.y, true);
        assert!(ui.get_can_open(), "hover before {action}");
        match action {
            "fold" => app.borrow_mut().toggle(project),
            "jump" => app.borrow_mut().go_to(other),
            "activity" => app.borrow_mut().happening(true),
            "filter" => app.borrow_mut().filter(true),
            "fit" => app.borrow_mut().everything(),
            "sidebar" => ui.invoke_fold_side(1),
            _ => {
                ui.set_library(true);
                slint::platform::update_timers_and_animations();
                ui.set_library(false);
                slint::platform::update_timers_and_animations();
            }
        }
        show(&ui, &app.borrow());
        assert!(!ui.get_can_open() && app.borrow().over_card.is_none(), "stale Open after {action}");
        ui.invoke_open_it();
        assert!(app.borrow().steer.opened.is_empty());
    }
    // Wheel zoom goes to the pointer and dragging empty space moves the canvas
    // at every level (Overview, Chats, Details, Read). Only explicit actions switch views.
    {
        fresh(&["One", "Two"], false);
        {
            let mut a = app.borrow_mut();
            a.steer = Default::default();
            a.steer.compact = true;
            a.obey();
            a.tree.layout();
            a.hand = crate::hand::Hand::new(a.whole());
            a.steer.all = true;
        }
        show(&ui, &app.borrow());
        let side = ui.get_side();
        let scroll = |x: f32, y: f32, dy: f32| {
            let position = slint::LogicalPosition::new(x, y);
            ui.window().dispatch_event(W::PointerMoved { position });
            ui.window().dispatch_event(W::PointerScrolled { position, delta_x: 0., delta_y: dy });
            app.borrow_mut().now += 250.;
            app.borrow_mut().draw();
            show(&ui, &app.borrow());
        };
        let drag_empty = |x0: f32, y0: f32, dx: f32, dy: f32| {
            let button = slint::platform::PointerEventButton::Left;
            let p0 = slint::LogicalPosition::new(x0, y0);
            let mid = slint::LogicalPosition::new(x0 + dx / 2., y0 + dy / 2.);
            let p1 = slint::LogicalPosition::new(x0 + dx, y0 + dy);
            let from = app.borrow().hand.cam;
            ui.window().dispatch_event(W::PointerMoved { position: p0 });
            ui.window().dispatch_event(W::PointerPressed { position: p0, button });
            ui.window().dispatch_event(W::PointerMoved { position: mid });
            ui.window().dispatch_event(W::PointerMoved { position: p1 });
            ui.window().dispatch_event(W::PointerReleased { position: p1, button });
            let a = app.borrow();
            assert!(!a.hand.dragging(), "drag target lost the release");
            let moved = from.to_screen(a.hand.cam.origin);
            assert!((moved.x + dx).hypot(moved.y + dy) < 1., "drag lost part of the gesture: {moved:?}");
            drop(a);
            app.borrow_mut().draw();
            show(&ui, &app.borrow());
        };
        // Overview: wheel zoom keeps world point under pointer, and empty-space drag pans.
        assert!(app.borrow().tree.overview);
        let one = app.borrow().tree.find(key("One")).unwrap();
        let one_mid = {
            let a = app.borrow();
            let r = a.tree.nodes[one as usize].r;
            a.hand.cam.to_screen(Point::new(r.x + r.w / 2., r.y + r.h / 2.))
        };
        let before_w = app.borrow().hand.cam.to_world(one_mid);
        scroll(side + one_mid.x, one_mid.y, 60.);
        assert!(app.borrow().hand.cam.zoom() > 1., "wheel was ignored");
        let after_w = app.borrow().hand.cam.to_world(one_mid);
        assert!((before_w.x - after_w.x).hypot(before_w.y - after_w.y) < 3., "overview wheel drifted");
        let ov_before = app.borrow().hand.cam.origin;
        drag_empty(side + 16., 120., 45., 20.);
        assert_ne!(app.borrow().hand.cam.origin, ov_before, "drag empty space in Overview");
        // Restoring a manual view uses its saved position and zoom, not Fit.
        {
            let mut a = app.borrow_mut();
            let here = a.place();
            a.everything();
            a.restore(here.clone(), false);
            assert_eq!(a.hand.cam, here.cam);
        }
        drag_empty(side + 61., 140., -45., -20.);
        for _ in 0..6 {
            scroll(side + one_mid.x, one_mid.y, 60.);
            assert!(app.borrow().tree.overview && app.borrow().tree.pair.is_none());
            assert_eq!((ui.get_depth(), ui.get_focus_node()), (0, -1));
            assert_eq!(app.borrow_mut().under(one_mid), Some(one), "project slipped off the pointer");
        }
        app.borrow_mut().zoom_level(1, Some(one));
        app.borrow_mut().now += 250.;
        app.borrow_mut().draw();
        show(&ui, &app.borrow());
        assert_eq!(app.borrow().tree.pair, Some(key("One")));
        for _ in 0..5 {
            scroll(side + 30., 120., -60.);
            assert_eq!(app.borrow().tree.pair, Some(key("One")));
            assert_eq!((ui.get_depth(), ui.get_focus_node()), (1, -1));
        }
        let origin_before = app.borrow().hand.cam.origin;
        drag_empty(side + 30., 120., 60., 30.);
        assert_ne!(app.borrow().hand.cam.origin, origin_before, "drag empty space in Chats");
        // The five wheel steps above can already be at the lower zoom limit.
        // Give each preview room for a full step out without the old forced zoom.
        for level in [2, 3] {
            scroll(side + 12., 120., 60.);
            let original = app.borrow().hand.cam;
            app.borrow_mut().zoom_level(level, Some(one));
            app.borrow_mut().now += 250.;
            app.borrow_mut().draw();
            show(&ui, &app.borrow());
            assert_eq!(ui.get_depth(), level, "entered level {level}");
            assert_eq!(app.borrow().hand.cam, original, "preview moved the map");
            let z_before = app.borrow().hand.to.zoom();
            scroll(side + 12., 120., -60.);
            assert!(app.borrow().hand.to.zoom() < z_before, "wheel zoom at level {level}");
            assert_eq!((ui.get_depth(), ui.get_focus_node()), (1, -1));
            app.borrow_mut().zoom_level(level, Some(one));
            app.borrow_mut().now += 250.;
            app.borrow_mut().draw();
            show(&ui, &app.borrow());
            let o_before = app.borrow().hand.cam.origin;
            drag_empty(side + 12., 120., 40., 25.);
            assert_ne!(app.borrow().hand.cam.origin, o_before, "drag empty space at level {level}");
            assert_eq!((ui.get_depth(), ui.get_focus_node()), (1, -1));
        }
        app.borrow_mut().steer = Default::default();
    }

    // Don't service a single Slint event while the reader delivers 256 trees.
    // Each tree has its own search index. Only the final one has a waiting chat.
    let (deliver, age) = window::deliveries(ui.as_weak(), app.clone());
    let send = move |generation| {
        let mut tree = Tree::default();
        let root = tree.add(NONE, "pc", What::Pc, Kind::Pc, format!("Map {generation}"), 0.);
        tree.nodes[0].usual = true;
        for i in 0..2048 {
            let id = format!("chat:test:{i}");
            tree.add(root, &id, What::Chat, Kind::Chat, format!("Sample {i}"), 0.);
        }
        if generation == 256 { tree.nodes[1].name = "Juniper".into(); tree.nodes[1].state = crate::tree::State::Waiting }
        tree.heat();
        let finder = Finder::new(&tree);
        deliver(window::News { tree, finder, trust: crate::load::Trust { live: true, ..Default::default() }, read_at: Instant::now() });
    };
    let queued = callbacks.lock().unwrap().len();
    let send = std::thread::spawn(move || {
        let mut baseline = 0.;
        for n in 1..=256 {
            send(n);
            if n == 32 { baseline = pc::memory().1 }
        }
        let end = pc::memory().1;
        eprintln!("stalled Slint loop, private MiB after 32 trees {baseline:.2}, after 256 trees {end:.2}");
        assert!(end < baseline + 16.);
        send
    }).join().unwrap();
    let dispatch = || {
        let mut q = callbacks.lock().unwrap();
        assert_eq!(q.len(), queued + 1);
        let f = q.pop().unwrap();
        drop(q);
        f();
    };
    dispatch();
    assert_eq!(app.borrow().tree.nodes[0].name, "Map 256");
    assert_eq!(ui.get_waiting_text(), "Someone is waiting");
    assert_eq!(app.borrow().finder.find("Juniper").first(), Some(&1));
    // Leave news waiting and verify the shortcut reaches the same handler
    // as the X synchronously in both views, with the map free to be saved.
    let closes = Rc::new(Cell::new(0));
    let (count, view) = (closes.clone(), app.clone());
    ui.window().on_close_requested(move || {
        let _ = view.borrow().place();
        count.set(count.get() + 1);
        slint::CloseRequestResponse::KeepWindowShown
    });
    send(257);
    ui.window().dispatch_event(W::CloseRequested);
    assert_eq!(closes.get(), 1);
    for (library, key, expected) in [(false, "q", 2), (true, "Q", 3)] {
        ui.set_library(library);
        assert!(ui.invoke_key(key.into(), true, false, false));
        assert_eq!(closes.get(), expected);
    }
    ui.set_library(false);
    dispatch();
    assert_eq!(app.borrow().tree.nodes[0].name, "Map 257");
    assert_eq!(ui.get_waiting(), 0);

    // Lose the last wake-up entirely. With the live feed quiet, only the
    // regular age timer can deliver the final change and clear the slot.
    slint::platform::update_timers_and_animations();
    age.restart();
    send(258);
    drop(callbacks.lock().unwrap().pop().unwrap());
    assert_eq!(app.borrow().tree.nodes[0].name, "Map 257");
    let start = Instant::now();
    while app.borrow().tree.nodes[0].name == "Map 257" && start.elapsed() < Duration::from_secs(7) {
        std::thread::sleep(Duration::from_millis(10));
        slint::platform::update_timers_and_animations();
    }
    eprintln!("last tree after a lost wake-up in {:.3} s", start.elapsed().as_secs_f32());
    assert_eq!(app.borrow().tree.nodes[0].name, "Map 258");
    send(259);
    dispatch();
    assert_eq!(app.borrow().tree.nodes[0].name, "Map 259");

    // The computer is the heading. Its menu sits above a separate two-way toggle.
    let chosen_tab = Rc::new(Cell::new(None));
    let picked = chosen_tab.clone();
    ui.on_library_tab(move |library| picked.set(Some(library)));
    press(side * 0.75, 70.);
    assert_eq!(chosen_tab.take(), Some(true), "Put Library below the computer name, in the right half of the toggle");
    press(side * 0.25, 70.);
    assert_eq!(chosen_tab.take(), Some(false), "Put Map below the computer name, in the left half of the toggle");
}

/// The normal reader can't make progress for thirty seconds. Its older
/// result must not restore a newly private title when it eventually arrives.
#[test]
fn privacy_while_the_reader_is_stalled() {
    use std::{fs, process::Command, os::windows::process::CommandExt};
    use crate::tree::{Kind, What, Tree, NONE};
    const FIXTURE: &str = "PC_MAP_STALL_FIXTURE";
    let Some(home) = std::env::var_os(FIXTURE) else {
        let home = std::env::temp_dir().join(format!("pc-map-delay-{}", std::process::id()));
        fs::create_dir(&home).unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "quiet::privacy_while_the_reader_is_stalled", "--nocapture"])
            .creation_flags(0x08000000).env(FIXTURE, &home).env("USERPROFILE", &home).env("LOCALAPPDATA", &home).status();
        fs::remove_dir_all(home).unwrap();
        assert!(result.unwrap().success());
        return
    };
    assert_eq!(std::env::var_os("USERPROFILE").as_ref(), Some(&home));
    assert_eq!(std::env::var_os("LOCALAPPDATA").as_ref(), Some(&home));
    let settings = std::path::PathBuf::from(home).join("Projects/pc-map/.cache/privacy.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let original = r#"{"prefixes":[],"keep":[]}"#;
    fs::write(&settings, original).unwrap();
    let mut tree = Tree::default();
    let root = tree.add(NONE,"pc",What::Pc,Kind::Pc,"Test".into(),0.);
    let chat = tree.add(root,"chat:test:name",What::Chat,Kind::Chat,"Juniper".into(),0.);
    tree.nodes[0].usual = true;
    tree.heat();
    let mut keeper = save::Keeper::new();
    keeper.see(&tree, 10, true, save::privacy());
    let (shown, time) = save::last().unwrap();
    let card = Card::open();
    let renderer = FemtoVGWGPURenderer::new(card.instance.clone(), card.device.clone(), card.queue.clone()).unwrap();
    let jobs = Jobs::default();
    slint::platform::set_platform(Box::new(NoScreen(NoWindow::new(renderer), jobs.clone()))).unwrap();
    let finder = Finder::new(&shown);
    let mut a = App::new(Gpu::new(&card.device, &card.queue, (1040, 800)), shown, finder, Default::default(), Arc::new(|| {}));
    a.saved = Some(time);
    let (ui, app) = stage(a);
    let (deliver, _age) = window::deliveries(ui.as_weak(), app.clone());
    let trust = app.borrow().trust.clone();
    let pump = || {
        slint::platform::update_timers_and_animations();
        let todo = std::mem::take(&mut *jobs.lock().unwrap());
        for f in todo { f() }
    };
    let visible = || !app.borrow().finder.find("Juniper").is_empty() || ui.get_peek_name() == "Juniper";
    app.borrow_mut().go_to(chat);
    app.borrow_mut().steer.peek = Some(tree.nodes[chat as usize].key);
    show(&ui, &app.borrow());
    assert_eq!(ui.get_peek_name(), "Juniper");
    let pause = |duration| {
        let end = Instant::now() + duration;
        while Instant::now() < end { pump(); std::thread::sleep(Duration::from_millis(10)) }
    };
    fs::write(&settings, "{").unwrap();
    pause(Duration::from_millis(900));
    fs::write(&settings, original).unwrap();
    pause(Duration::from_secs(2));
    assert!(visible(), "a fleeting read error blanked the window");
    let at = Instant::now();
    fs::write(&settings, r#"{"prefixes":["Juniper"],"keep":[]}"#).unwrap();
    while visible() && at.elapsed() < Duration::from_secs(10) { pause(Duration::from_millis(25)) }
    let elapsed = at.elapsed();
    let hidden = !visible();
    let saved = save::folder().join("last.map");
    let anonymous = || !String::from_utf8_lossy(&fs::read(&saved).unwrap()).contains("Juniper");
    while !anonymous() && at.elapsed() < Duration::from_secs(10) { pause(Duration::from_millis(25)) }
    let removed = anonymous();
    pause(Duration::from_secs(30).saturating_sub(at.elapsed()));
    keeper.see(&tree, 11, true, trust.under);
    assert!(!deliver(window::News { finder: Finder::new(&tree), tree, trust, read_at: at }));
    pump();
    eprintln!("hidden {hidden} after {elapsed:?}, visible after late result {}", visible());
    assert!(hidden && !visible(), "old title survived or returned");
    assert!(removed && anonymous(), "old title remained in the save or came back");
}
