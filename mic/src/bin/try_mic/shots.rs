//! Every state of the panel, the row, and the icon, drawn into picture files. Nothing reaches the screen.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use desk_mic::made::mic;
use desk_mic::screens::panel::{self, REM, View};
use desk_mic::screens::words::{Face, words};
use desk_mic::screens::{Switch, draw};
use desk_mic::{App, Mic, Now, State};
use slint::ComponentHandle;
use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter, WindowEvent, set_platform};

struct Off(Instant);

thread_local! {
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
    static LAST: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

impl Platform for Off {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let w = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        w.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: SCALE.get() });
        LAST.with(|l| *l.borrow_mut() = Some(w.clone()));
        Ok(w)
    }
    fn duration_since_start(&self) -> Duration {
        self.0.elapsed()
    }
}

fn app(name: &str, state: State, minutes: u64) -> App {
    let since = (minutes > 0).then(|| SystemTime::now() - Duration::from_secs(minutes * 60 + 5));
    App { key: name.into(), name: name.into(), program: None, state, since, on: vec!["a".into()], shared: false }
}

fn now(muted: bool, apps: Vec<App>) -> Now {
    Now { mics: vec![Mic { muted: Some(muted), ..mic("a") }], apps, mute_all: muted, ..Default::default() }
}

/// The mockup's three first, in its own words.
fn states() -> Vec<(&'static str, Now)> {
    use State::*;
    let undone = Some(SystemTime::now());
    let calm = || vec![app("T3 Code", Open, 0), app("Discord", Closed, 0), app("Epic Games", Closed, 0)];
    let mut fought = now(true, vec![app("Discord", Listening, 3), app("Epic Games", Closed, 0)]);
    fought.mics[0] = Mic { muted: Some(false), undone, ..mic("a") };
    let mut moment = now(true, calm());
    moment.mics[0].undone = undone;
    let mut soft = now(true, vec![app("Discord", Listening, 0)]);
    soft.mics[0].mutes_itself = Some(false);
    let mut two = now(false, calm());
    two.mics.push(Mic { muted: Some(true), ..mic("b") });
    vec![
        ("nobody", now(false, calm())),
        ("listening", now(false, vec![app("EA SPORTS FC", Listening, 12), app("Discord", Listening, 40), app("T3 Code", Open, 0), app("Epic Games", Closed, 0)])),
        ("muted", now(true, vec![app("EA SPORTS FC", Listening, 0), app("Discord", Listening, 0), app("Epic Games", Closed, 0)])),
        ("unmuted-by-something", fought),
        ("unmuted-for-a-moment", moment),
        ("muted-in-software", soft),
        ("dictating-muted", now(true, vec![app("T3 Code", Listening, 0), app("Discord", Closed, 0)])),
        ("not-sure", Now { unread: 1, ..now(true, calm()) }),
        ("no-mic", Now { mics: vec![], ..now(false, vec![]) }),
        ("two-mics", two),
        ("long", now(false, vec![app("Tom Clancy's Rainbow Six\u{ae} Siege X Vulkan Edition", Listening, 754), app("NVIDIA Broadcast", Open, 0)])),
        ("many", now(false, (1..=30).map(|i| app(&format!("App number {i}"), if i < 4 { Listening } else { Closed }, 0)).collect())),
    ]
}

fn view(now: &Now) -> View {
    let switch = |id: &str, text: &str, on| Switch { id: id.into(), text: text.into(), on };
    View {
        words: words(now, SystemTime::now(), &|_| "14:02".into()),
        keys: "Ctrl+Alt+M".into(),
        switches: vec![switch("shortcut", "Ctrl+Alt+M mutes and unmutes", true), switch("sign", "Show mute changes on screen", true), switch("sound", "Play a quiet sound when mute changes", false), switch("talk", "Push to talk", false), switch("keep", "Stay muted after a restart", true)],
    }
}

fn save(to: &Path, w: usize, h: usize, px: &[u8]) {
    let mut e = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(to).unwrap()), w as u32, h as u32);
    e.set_color(png::ColorType::Rgb);
    e.write_header().unwrap().write_image_data(px).unwrap();
}

/// The window that was made last, at this size, as a picture.
fn draw_last(to: &Path, size: impl Fn() -> [f32; 2]) {
    let window = LAST.with(|l| l.borrow().clone()).expect("a window");
    let mut px = vec![];
    let (mut w, mut h) = (0, 0);
    // What's measured while drawing is only right the time after.
    for _ in 0..3 {
        [w, h] = size().map(|v| (v * SCALE.get()).round() as usize);
        window.set_size(slint::PhysicalSize::new(w as u32, h as u32));
        px = vec![PremultipliedRgbaColor::default(); w * h];
        slint::platform::update_timers_and_animations();
        window.request_redraw();
        window.draw_if_needed(|r| drop(r.render(&mut px, w)));
    }
    save(to, w, h, &px.iter().flat_map(|p| [p.red, p.green, p.blue]).collect::<Vec<_>>());
}

pub fn all(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    set_platform(Box::new(Off(Instant::now()))).expect("only one platform");
    for scale in [1.0, 2.0] {
        SCALE.set(scale);
        for (name, now) in states() {
            let view = view(&now);
            let win = panel::build(&view, 1000.0).unwrap();
            panel::pretend(&win, 1.0, false);
            win.show().unwrap();
            draw_last(&folder.join(format!("{name}-{scale}x.png")), || [win.get_wide(), win.get_tall()]);
            if name == "nobody" || name == "muted-in-software" {
                panel::pretend(&win, 1.0, true);
                draw_last(&folder.join(format!("more-{name}-{scale}x.png")), || [win.get_wide(), win.get_tall()]);
            }
            let row = panel::row(&view.words).unwrap();
            row.show().unwrap();
            draw_last(&folder.join(format!("row-{name}-{scale}x.png")), || [370.0 / 14.0 * 14.0, 48.0]);
        }
    }
    icons(&folder.join("icons.png"));
    println!("  drawn, with text at {REM} px");
}

/// Each state at each size Windows uses, on a dark taskbar and a light one, at eight times the size and at its own.
fn icons(to: &Path) {
    let sizes = [16usize, 20, 24, 32];
    let (big, cell) = (6, 32 * 6 + 60);
    let (w, h) = (cell * sizes.len(), (cell - 40) * 6);
    let mut out = vec![0u8; w * h * 3];
    for (row, (face, light)) in [false, true].iter().flat_map(|l| [Face::Live, Face::On, Face::Muted].map(|f| (f, *l))).enumerate() {
        let back = if light { [0xF3u8, 0xF3, 0xF3] } else { [0x1C, 0x20, 0x22] };
        let top = row * (cell - 40);
        for px in out[top * w * 3..(top + cell - 40) * w * 3].chunks_exact_mut(3) {
            px.copy_from_slice(&back);
        }
        for (col, size) in sizes.iter().enumerate() {
            let px = draw::pixels(face, light, *size);
            let mut put = |x: usize, y: usize, p: &[u8]| {
                let at = (y * w + x) * 3;
                let mix = |new: u8, old: u8| ((new as u32 * p[3] as u32 + old as u32 * (255 - p[3] as u32)) / 255) as u8;
                out[at..at + 3].copy_from_slice(&[mix(p[2], back[0]), mix(p[1], back[1]), mix(p[0], back[2])]);
            };
            for (i, p) in px.chunks_exact(4).enumerate() {
                let (x, y) = (i % size, i / size);
                put(col * cell + 4 + x, top + 8 + y, p);
                for j in 0..big * big {
                    put(col * cell + 48 + x * big + j % big, top + 8 + y * big + j / big, p);
                }
            }
        }
    }
    save(to, w, h, &out);
}
