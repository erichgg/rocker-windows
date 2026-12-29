//! The dock's windows on the screen: the two pieces and a shadow under each. A piece is drawn again only when what's
//! in it has changed, and while the dock is hidden its windows don't exist at all.
//!
//! Each piece is two windows because of two rules in the design. The shadow must let presses through, and Windows
//! decides that for a whole window. And a press must count from a cell down to the bottom edge of the screen, so the
//! piece's own window reaches down there, clear but for the strips under its cells.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::draw::{self, Canvas, Colour, Glass, Words};
use crate::model::{CellId, Rect, View};
use crate::names::{self, Named, Shared, Sheet};
use crate::scene::{self, Laid, Piece};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Which {
    Apps,
    Status,
}

struct Up {
    glass: Glass,
    shadow: Glass,
    /// What was last handed to Windows, so the same picture is never drawn twice.
    piece: Option<Piece>,
    shadow_for: (i32, i32, u8),
    /// How far the shadow's window reaches past the piece.
    reach: i32,
    sheet: Shared,
}

pub struct Shown {
    class: String,
    pub(crate) prepared: bool,
    pub words: Words,
    up: [Option<Up>; 2],
    laid: Option<Laid>,
    /// How far down the pieces are pushed, while they slide.
    down: i32,
    press: Option<Rc<dyn Fn(i32)>>,
    app_ids: HashMap<String, i32>,
}

thread_local! {
    /// Every piece's names, by its window, for the window's own code to find.
    static SHEETS: RefCell<Vec<(isize, Shared)>> = const { RefCell::new(Vec::new()) };
}

/// The names in a dock window, if it's one.
pub fn sheet_of(window: isize) -> Option<Shared> {
    SHEETS.with(|s| s.borrow().iter().find(|(w, _)| *w == window).map(|(_, s)| s.clone()))
}

pub fn add_sheet(window: isize, sheet: Shared) {
    SHEETS.with(|s| s.borrow_mut().push((window, sheet)));
}

pub fn remove_sheet(window: isize) {
    names::gone(window);
    SHEETS.with(|s| s.borrow_mut().retain(|(w, _)| *w != window));
}

/// A number for each cell that stays the same from one drawing to the next.
fn fixed_number(id: CellId) -> Option<i32> {
    Some(match id {
        CellId::Start => 1,
        CellId::Rocker => 9,
        CellId::More => 2,
        CellId::Arrow => 3,
        CellId::Quick => 4,
        CellId::Bell => 7,
        CellId::Clock => 8,
        CellId::App(_) => return None,
    })
}

/// The same cell after the apps have changed, since an app is numbered by its place in the row.
pub fn find(key: &str, laid: &scene::Laid, view: &View) -> Option<CellId> {
    laid.apps.cells.iter().chain(&laid.status.cells).map(|c| c.id).find(|id| key_of(*id, view) == key)
}

pub fn key_of(id: CellId, view: &View) -> String {
    match id {
        CellId::Start => "start".into(),
        CellId::Rocker => "rocker".into(),
        CellId::More => "more".into(),
        CellId::Arrow => "tray".into(),
        CellId::Quick => "quick-controls".into(),
        CellId::Bell => "notifications".into(),
        CellId::Clock => "clock".into(),
        CellId::App(i) => format!("app:{}", view.apps.get(i).map(|a| a.key.as_str()).unwrap_or_default()),
    }
}

impl Shown {
    /// `class` is the window class the caller registered with `draw::register`.
    pub fn new(class: &str) -> Shown {
        Shown { class: class.into(), prepared: false, words: Words::new(), up: [None, None], laid: None, down: 0, press: None, app_ids: HashMap::new() }
    }

    /// What runs when a screen reader presses a cell.
    pub fn on_press(&mut self, press: Rc<dyn Fn(i32)>) {
        self.press = Some(press);
    }

    pub fn is_up(&self) -> bool {
        self.up.iter().any(Option::is_some)
    }

    pub(crate) fn reveal(&mut self) {
        self.prepared = false;
        for up in self.up.iter().flatten() {
            up.shadow.show();
            up.glass.show();
        }
    }

    pub(crate) fn visible(&self) -> bool {
        self.ready() && self.up.iter().flatten().all(|up| unsafe {
            windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(up.glass.hwnd()).as_bool()
        })
    }

    pub fn ready(&self) -> bool {
        self.up.iter().all(|up| up.as_ref().is_some_and(|up| up.piece.is_some()))
    }

    pub fn laid(&self) -> Option<&Laid> {
        self.laid.as_ref()
    }

    pub fn cell_of(&self, number: i32, view: &View) -> Option<CellId> {
        let laid = self.laid.as_ref()?;
        laid.apps.cells.iter().chain(&laid.status.cells).find_map(|cell| {
            let id = fixed_number(cell.id).or_else(|| self.app_ids.get(&key_of(cell.id, view)).copied());
            (id == Some(number)).then_some(cell.id)
        })
    }

    pub fn which(&self, window: isize) -> Option<Which> {
        [Which::Apps, Which::Status].into_iter().find(|w| self.up[*w as usize].as_ref().is_some_and(|u| u.glass.0 == window))
    }

    pub fn windows(&self) -> Vec<isize> {
        self.up.iter().flatten().flat_map(|u| [u.glass.0, u.shadow.0]).collect()
    }

    /// Put the dock on the screen as this view says, drawing only the pieces that changed. Returns how many windows it
    /// handed a new picture to.
    pub fn draw(&mut self, view: &View, screen: Rect) -> usize {
        let laid = scene::lay_out(view, screen, &self.words);
        let mut drawn = 0;
        let mut order = [(Which::Apps, &laid.apps), (Which::Status, &laid.status)];
        // Expand first when the join moves so the old surface stays covered.
        if view.solid && self.laid.as_ref().is_some_and(|old| old.status.at.x > laid.status.at.x) { order.reverse(); }
        for (which, piece) in order {
            let i = which as usize;
            if self.up[i].is_none() {
                let title = if which == Which::Apps { "Rocker dock: apps" } else { "Rocker dock: status" };
                let (Some(shadow), Some(glass)) = (Glass::make(&self.class, "Rocker dock: shadow", true), Glass::make(&self.class, title, false)) else { continue };
                let name = if which == Which::Apps { "Rocker’s taskbar, apps" } else { "Rocker’s taskbar, status" };
                let sheet: Shared = Rc::new(RefCell::new(Sheet { window: glass.0, title: name.into(), ..Default::default() }));
                SHEETS.with(|s| s.borrow_mut().push((glass.0, sheet.clone())));
                self.up[i] = Some(Up { glass, shadow, piece: None, shadow_for: (0, 0, 0), reach: 0, sheet });
            }
            let Some(up) = self.up[i].as_mut() else { continue };
            let fresh = up.piece.is_none();
            // The shadow only depends on the piece's size and how dark it is, so it's seldom drawn again.
            let key = (piece.at.w, piece.at.h, (view.look.shadow * 255.0) as u8);
            let reach = shadow_reach(view.scale);
            up.reach = reach;
            let shadow_at = (piece.at.x - reach, piece.at.y - reach + self.down);
            if up.shadow_for != key {
                let picture = shadow_picture(piece, view, screen);
                up.shadow.present(&picture, shadow_at.0, shadow_at.1);
                up.shadow_for = key;
                drawn += 1;
            } else if up.piece.as_ref().is_some_and(|p| p.at != piece.at) {
                up.shadow.place(shadow_at.0, shadow_at.1);
            }
            if up.piece.as_ref().is_none_or(|p| p.ops != piece.ops || p.window.w != piece.window.w || p.window.h != piece.window.h) {
                let picture = draw::render(&piece.ops, piece.window.w, piece.window.h, &self.words);
                if !up.glass.present(&picture, piece.window.x, piece.window.y + self.down) {
                    continue;
                }
                drawn += 1;
            } else if up.piece.as_ref().is_some_and(|p| p.window != piece.window) {
                up.glass.place(piece.window.x, piece.window.y + self.down);
            }
            {
                let mut sheet = up.sheet.borrow_mut();
                sheet.at = piece.at;
                sheet.press = self.press.clone();
                sheet.cells = piece.cells.iter().map(|c| {
                    let key = key_of(c.id, view);
                    let next = self.app_ids.len() as i32 + 100;
                    let id = fixed_number(c.id).unwrap_or_else(|| *self.app_ids.entry(key.clone()).or_insert(next));
                    Named { id, key, name: c.name.clone(), at: c.at }
                }).collect();
            }
            up.piece = Some(piece.clone());
            if fresh && !self.prepared {
                up.shadow.show();
                up.glass.show();
            }
        }
        self.laid = Some(laid);
        drawn
    }

    /// Push both pieces this far down, without drawing anything again. For the slide.
    pub fn slide(&mut self, down: i32) {
        self.down = down;
        for up in self.up.iter().flatten() {
            if let Some(p) = &up.piece {
                up.glass.place(p.window.x, p.window.y + down);
                up.shadow.place(p.at.x - up.reach, p.at.y - up.reach + down);
            }
        }
    }

    /// Take the dock off the screen. Its windows are destroyed, not made see-through.
    pub fn hide(&mut self) {
        for up in self.up.iter_mut().filter_map(Option::take) {
            names::gone(up.glass.0);
            SHEETS.with(|s| s.borrow_mut().retain(|(w, _)| *w != up.glass.0));
            up.glass.destroy();
            up.shadow.destroy();
        }
        self.laid = None;
        self.down = 0;
    }

    /// The pictures as they'd be handed to Windows, for looking at: each with where its top left corner goes.
    pub fn pictures(&self, view: &View, screen: Rect) -> Vec<(&'static str, Canvas, (i32, i32))> {
        let laid = scene::lay_out(view, screen, &self.words);
        let reach = shadow_reach(view.scale);
        let mut out = Vec::new();
        for (name, piece) in [("apps", &laid.apps), ("status", &laid.status)] {
            if !view.solid { out.push((if name == "apps" { "apps-shadow" } else { "status-shadow" }, shadow_picture(piece, view, screen), (piece.at.x - reach, piece.at.y - reach))); }
            out.push((name, draw::render(&piece.ops, piece.window.w, piece.window.h, &self.words), (piece.window.x, piece.window.y)));
        }
        out
    }
}

/// How far the shadow's picture reaches past the piece on each side.
fn shadow_reach(scale: f32) -> i32 {
    (scene::SHADOW_BLUR * scale * 1.5).ceil() as i32
}

fn shadow_picture(piece: &Piece, view: &View, screen: Rect) -> Canvas {
    if view.solid { return Canvas::new(1, 1); }
    let s = view.scale;
    let shape = draw::shadow(piece.at.w as f32, piece.at.h as f32, scene::ROUND * s, scene::SHADOW_BLUR * s, scene::SHADOW_DOWN * s);
    // Nothing below the bottom edge of the screen is ever seen, so it isn't kept.
    let tall = shape.tall.min(screen.bottom() - (piece.at.y - shape.top)).max(1);
    let mut c = Canvas::new(shape.wide, tall);
    c.cover(&shape.cover[..(shape.wide * tall) as usize], shape.wide, tall, 0, 0, Colour::BLACK.at(view.look.shadow));
    c
}
