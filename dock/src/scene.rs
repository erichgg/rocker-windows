//! Where everything on the dock goes: design/windows-look/DOCK.md sections 1, 8, 9, and 10, as numbers. It turns a
//! `View` into two pieces, each a list of things to draw and a list of cells that can be pressed. Nothing here draws
//! or touches Windows, so tests check it against the design's own figures.
//!
//! Lengths are the design's, at 100% scaling, and every one is multiplied by the screen's scaling.

use crate::draw::{Measure, Op};
use crate::look::{self, Mark, Tint};
use crate::model::{App, CellId, Face, Mic, Net, Rect, View};

pub const HIGH: f32 = 51.0;
pub const STRIP: f32 = 48.0;
/// The gap under each piece, and from the status piece to the right edge.
pub const GAP: f32 = 10.0;
pub const ROUND: f32 = 14.0;
/// The shadow under each piece: the web's blur, and how far down it's moved.
pub const SHADOW_BLUR: f32 = 26.0;
pub const SHADOW_DOWN: f32 = 9.0;
const END: f32 = 9.0;
const BETWEEN: f32 = 4.0;
const CELL: f32 = 39.0;
pub const ICON: f32 = 30.0;
const SMALL: f32 = 32.0;
/// How close the apps piece may come to the status piece before apps go into the "+4" list.
const KEEP_APART: f32 = 15.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub id: CellId,
    /// What's drawn, on the screen.
    pub at: Rect,
    /// Where a press counts: the cell and everything under it, down to the bottom edge of the screen.
    pub press: Rect,
    /// What a screen reader says, which is also what shows when he points at one of the small ones.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    /// The round-cornered piece itself, on the screen.
    pub at: Rect,
    /// Its window: the piece, and the strip under it where presses still count.
    pub window: Rect,
    /// In the window's own pixels.
    pub ops: Vec<Op>,
    pub cells: Vec<Cell>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Laid {
    pub apps: Piece,
    pub status: Piece,
    /// The apps that didn't fit, by their place in `View::apps`. They're listed behind the "+4" cell.
    pub more: Vec<usize>,
}

impl Laid {
    pub fn cell_at(&self, x: i32, y: i32) -> Option<&Cell> {
        if self.apps.at == self.apps.window && self.apps.at.holds(x, y) && x < self.apps.at.x + self.apps.at.h / 4 {
            return self.apps.cells.first();
        }
        self.apps.cells.iter().chain(&self.status.cells).find(|c| c.press.holds(x, y))
    }

    pub fn cell(&self, id: CellId) -> Option<&Cell> {
        self.apps.cells.iter().chain(&self.status.cells).find(|c| c.id == id)
    }
}

/// How wide the apps piece is with this many icons and no names: the design's "119 + 43n".
pub fn apps_width(icons: usize) -> f32 {
    119.0 + (CELL + BETWEEN) * icons as f32
}

pub fn lay_out(view: &View, screen: Rect, measure: &dyn Measure) -> Laid {
    let mut status = status(view, screen, measure);
    let s = view.scale;
    let middle = screen.x as f32 + screen.w as f32 / 2.0;
    let room = 2.0 * (status.at.x as f32 - KEEP_APART * s - middle) / s;
    let (mut apps, more) = apps(view, screen, measure, room);
    if view.solid {
        let strip = crate::bar::strip(screen, s);
        let split = status.at.x;
        stretch(&mut apps, Rect { w: split - strip.x, ..strip }, view);
        stretch(&mut status, Rect { x: split, w: strip.right() - split, ..strip }, view);
        if let Some(clock) = status.cells.last_mut() {
            clock.press.w = strip.right() - clock.press.x;
        }
    }
    Laid { apps, status, more }
}

// Expand the two existing surfaces to meet. Keep the content aligned with
// the floating pieces and replace only their backgrounds and vertical inset.
fn stretch(piece: &mut Piece, at: Rect, view: &View) {
    let dx = (piece.at.x - at.x) as f32;
    let dy = (at.h - piece.at.h) / 2;
    for cell in &mut piece.cells {
        cell.at.y += at.y - piece.at.y + dy;
        cell.press = Rect { y: at.y, h: at.h, ..cell.at };
    }
    piece.at = at;
    piece.window = at;
    let fill = |h, colour| Op::Round { x: 0., y: 0., w: at.w as f32, h, r: 0., colour };
    piece.ops[0] = fill(at.h as f32, view.look.panel);
    piece.ops[1] = fill(1., view.look.line);
    piece.ops.retain(|op| !matches!(op, Op::Catch { .. }));
    for op in &mut piece.ops[2..] {
        let (x, y) = match op {
            Op::Round { x, y, .. } | Op::Ring { x, y, .. } | Op::Picture { x, y, .. }
            | Op::Mark { x, y, .. } | Op::Words { x, base: y, .. } => (x, y),
            Op::Catch { .. } => continue,
        };
        *x += dx;
        *y += dy as f32;
    }
}

/// What a screen reader says for an app's cell: its name, and what state it's in.
pub fn app_name(a: &App) -> String {
    let mut out = a.name.clone();
    match a.windows.len() {
        0 => out += ", not open",
        1 => {}
        n => out += &format!(", {n} windows"),
    }
    if a.wants {
        out += ", wants you";
    }
    if a.front {
        out += ", in front";
    }
    out
}

pub fn mic_words(mic: &Mic) -> String {
    match mic {
        Mic::Listening { app, more: 0, .. } => format!("{app} is listening"),
        Mic::Listening { app, more, .. } => format!("{app} and {more} more are listening"),
        Mic::Quiet => "Mic: nobody is listening".into(),
        Mic::Discord(words) => words.clone(),
        Mic::Muted => "Mic is muted".into(),
        Mic::Unknown => "Mic: can't tell if it's muted".into(),
    }
}

struct Maker<'a> {
    view: &'a View,
    s: f32,
    ops: Vec<Op>,
    cells: Vec<Cell>,
    /// The piece's top left corner on the screen, and the screen's bottom edge.
    origin: (i32, i32),
    bottom: i32,
}

impl Maker<'_> {
    /// A cell `w` wide starting `x` from the piece's left edge, with its square if the pointer or a press is on it.
    fn cell(&mut self, id: CellId, x: f32, w: f32, high: f32, round: f32, name: String, lit: bool) {
        let (s, look) = (self.s, self.view.look);
        let y = (HIGH - high) / 2.0;
        let back = if self.view.pressed == Some(id) {
            Some(look.ctl_hover)
        } else if lit || self.view.pointer == Some(id) {
            Some(look.ctl)
        } else {
            None
        };
        if let Some(colour) = back {
            self.ops.push(Op::Round { x: x * s, y: y * s, w: w * s, h: high * s, r: round * s, colour });
        }
        let at = Rect::new(self.origin.0 + (x * s).round() as i32, self.origin.1 + (y * s).round() as i32, (w * s).round() as i32, (high * s).round() as i32);
        let press = Rect { h: self.bottom - at.y, ..at };
        self.ops.push(Op::Catch { x: at.x - self.origin.0, y: at.bottom() - self.origin.1, w: at.w, h: self.bottom - at.bottom() });
        self.cells.push(Cell { id, at, press, name });
    }

    fn face(&mut self, face: &Face, x: f32, y: f32, size: f32, start: bool) {
        let (s, look) = (self.s, self.view.look);
        match face {
            Face::Ours(m) => {
                let lit = if start { look.start } else { look.lit };
                let (parts, grid) = look::mark(*m, Tint::Two { lit, body: look.body });
                self.ops.push(Op::Mark { parts, grid, x: (x * s).round(), y: (y * s).round(), size: (size * s).round(), fill: look::fill_of(*m), crossed: None });
            }
            Face::Real(picture) => self.ops.push(Op::Picture { picture: picture.clone(), x: (x * s).round(), y: (y * s).round(), w: (size * s).round(), h: (size * s).round() }),
            Face::Blank => self.ops.push(Op::Round { x: (x + 4.0) * s, y: (y + 4.0) * s, w: (size - 8.0) * s, h: (size - 8.0) * s, r: 8.0 * s, colour: look.ctl_hover }),
        }
    }

    fn flat(&mut self, mark: Mark, x: f32, size: f32, colour: crate::draw::Colour, crossed: bool) {
        let s = self.s;
        let (parts, grid) = look::mark(mark, Tint::Flat(colour));
        self.ops.push(Op::Mark { parts, grid, x: x * s, y: (HIGH - size) / 2.0 * s, size: size * s, fill: look::fill_of(mark), crossed: crossed.then_some(colour) });
    }

    /// One line of words with its middle on `middle`, measured down from the piece's top.
    fn words(&mut self, text: &str, x: f32, middle: f32, px: f32, bold: bool, colour: crate::draw::Colour) {
        // Barlow's letters stand 1.0 of the size above the baseline and hang 0.2 below it.
        self.ops.push(Op::Words { text: text.into(), x: x * self.s, base: (middle + 0.4 * px) * self.s, px: px * self.s, bold, colour });
    }
}

fn piece(view: &View, screen: Rect, left: i32, wide: f32, m: Maker) -> Piece {
    let s = view.scale;
    let at = Rect::new(left, m.origin.1, (wide * s).round() as i32, (HIGH * s).round() as i32);
    let mut ops = vec![
        // The fill is 96% there, with no blur behind it, and the border sits on top of its edge.
        Op::Round { x: 0.0, y: 0.0, w: at.w as f32, h: at.h as f32, r: ROUND * s, colour: view.look.panel.at(0.96) },
        Op::Ring { x: 0.0, y: 0.0, w: at.w as f32, h: at.h as f32, r: ROUND * s, width: s.max(1.0).round(), colour: view.look.line },
    ];
    ops.extend(m.ops);
    Piece { at, window: Rect { h: screen.bottom() - at.y, ..at }, ops, cells: m.cells }
}

fn status(view: &View, screen: Rect, measure: &dyn Measure) -> Piece {
    let (s, look, st, fs) = (view.scale, view.look, &view.status, view.text.times());
    // The clock's two lines, measured first, because the piece is as wide as what's in it.
    let (time_px, date_px) = (13.0 * fs, 12.0 * fs);
    let words_wide = measure.width(&st.time, time_px * s, true).max(measure.width(&st.date, date_px * s, false)) / s;
    let mic_wide = match &st.mic {
        Mic::Listening { face, .. } if *face != Face::Blank => 17.0 + 6.0 + 17.0 + 15.0,
        _ => SMALL,
    };
    let wides = [SMALL, mic_wide, SMALL, SMALL, SMALL, 9.0 + words_wide.ceil() + 8.0];
    let wide = 2.0 + 2.0 * END + wides.iter().sum::<f32>() + BETWEEN * (wides.len() - 1) as f32;
    let left = screen.right() - ((GAP + wide) * s).round() as i32;
    let top = screen.bottom() - ((GAP + HIGH) * s).round() as i32;
    let mut m = Maker { view, s, ops: Vec::new(), cells: Vec::new(), origin: (left, top), bottom: screen.bottom() };

    let mut x = 1.0 + END;
    let mut next = |w: f32| {
        let at = x;
        x += w + BETWEEN;
        at
    };
    let at = next(SMALL);
    m.cell(CellId::Arrow, at, SMALL, SMALL, 6.0, "Show hidden icons".into(), false);
    m.flat(Mark::Arrow, at + (SMALL - 14.0) / 2.0, 14.0, look.soft, false);

    let at = next(mic_wide);
    let name = format!("Quick controls. {}. {}. {}", mic_words(&st.mic), st.net_words, st.sound_words);
    m.cell(CellId::Quick, at, mic_wide + 2. * (BETWEEN + SMALL), SMALL, 6.0, name, false);
    match &st.mic {
        Mic::Listening { face, .. } if *face != Face::Blank => {
            m.flat(Mark::Mic, at + 7.5, 17.0, look.bad, false);
            m.face(face, at + 7.5 + 17.0 + 6.0, (HIGH - 17.0) / 2.0, 17.0, false);
        }
        Mic::Listening { .. } | Mic::Unknown => m.flat(Mark::Mic, at + (SMALL - 17.0) / 2.0, 17.0, look.bad, false),
        Mic::Quiet | Mic::Discord(_) => m.flat(Mark::Mic, at + (SMALL - 17.0) / 2.0, 17.0, look.soft, false),
        Mic::Muted => m.flat(Mark::Mic, at + (SMALL - 17.0) / 2.0, 17.0, look.ink, true),
    }

    let at = next(SMALL);
    let net = if st.net == Net::Wifi { Mark::Wifi } else { Mark::Network };
    m.flat(net, at + (SMALL - 14.0) / 2.0, 14.0, if st.net == Net::None { look.soft } else { look.ink }, st.net == Net::None);

    let at = next(SMALL);
    m.flat(Mark::Sound, at + (SMALL - 15.0) / 2.0, 15.0, look.ink, st.sound_muted);

    let at = next(SMALL);
    m.cell(CellId::Bell, at, SMALL, SMALL, 6.0, "Notifications".into(), false);
    m.flat(Mark::Bell, at + (SMALL - 14.0) / 2.0, 14.0, look.ink, false);

    let clock_wide = wides[5];
    let at = next(clock_wide);
    m.cell(CellId::Clock, at, clock_wide, SMALL, 6.0, format!("{}, {}", st.time, st.date_long), false);
    // Two lines, each 1.2 of its size high, together in the middle of the piece, and both ending 8 from the cell's edge.
    let (line1, line2) = (1.2 * time_px, 1.2 * date_px);
    let block_top = (HIGH - line1 - line2) / 2.0;
    let right = at + clock_wide - 8.0;
    m.words(&st.time, right - measure.width(&st.time, time_px * s, true) / s, block_top + line1 / 2.0, time_px, true, look.ink);
    m.words(&st.date, right - measure.width(&st.date, date_px * s, false) / s, block_top + line1 + line2 / 2.0, date_px, false, look.soft);

    piece(view, screen, left, wide, m)
}

/// Which apps are on the dock itself when not all fit, and which are behind the "+4" cell. `cells` is how many cells
/// there's room for, and one of them is the "+4" cell itself.
///
/// Pinned apps are never in the list, and neither is the app in front: it takes the last place in the row.
pub fn choose(apps: &[App], cells: usize) -> (Vec<usize>, Vec<usize>) {
    if apps.len() <= cells {
        return ((0..apps.len()).collect(), Vec::new());
    }
    let room = cells.saturating_sub(1);
    let pinned = apps.iter().filter(|a| a.pinned).count().min(room);
    let mut others = room - pinned;
    let (mut seen_pinned, mut shown) = (0, Vec::new());
    for (i, a) in apps.iter().enumerate() {
        if a.pinned && seen_pinned < pinned {
            seen_pinned += 1;
            shown.push(i);
        } else if !a.pinned && others > 0 {
            others -= 1;
            shown.push(i);
        }
    }
    if let Some(front) = apps.iter().position(|a| a.front)
        && !shown.contains(&front)
    {
        // The last one that isn't pinned gives up its place. If every place is a pinned app's, the last of those does.
        let out = shown.iter().rposition(|&i| !apps[i].pinned).or(shown.len().checked_sub(1));
        if let Some(out) = out {
            shown.remove(out);
            shown.push(front);
        }
    }
    let more = (0..apps.len()).filter(|i| !shown.contains(i)).collect();
    (shown, more)
}

fn apps(view: &View, screen: Rect, measure: &dyn Measure, room: f32) -> (Piece, Vec<usize>) {
    let (s, look, fs) = (view.scale, view.look, view.text.times());
    let name_px = 13.0 * fs;
    let named_wide = |a: &App| 6.0 + ICON + 8.0 + (measure.width(&a.name, name_px * s, true) / s).ceil() + 12.0;
    let total = |shown: &[usize], names: bool, more: bool| {
        let cells: f32 = shown.iter().map(|&i| if names && view.apps[i].wants { named_wide(&view.apps[i]) } else { CELL }).sum();
        let n = shown.len() + more as usize;
        // The same sum as "119 + 43n", with a named cell's own width in place of 39.
        apps_width(0) + cells + if more { CELL } else { 0.0 } + BETWEEN * n as f32
    };
    let all: Vec<usize> = (0..view.apps.len()).collect();
    // First the names go, then the last cell becomes a number.
    let (shown, more, names) = if total(&all, true, false) <= room {
        (all, Vec::new(), true)
    } else if total(&all, false, false) <= room {
        (all, Vec::new(), false)
    } else {
        let cells = (((room - apps_width(0)) / (CELL + BETWEEN)).floor().max(2.0)) as usize;
        let (shown, more) = choose(&view.apps, cells);
        (shown, more, false)
    };
    let wide = total(&shown, names, !more.is_empty());
    let left = screen.x + ((screen.w as f32 - wide * s) / 2.0).round() as i32;
    let top = screen.bottom() - ((GAP + HIGH) * s).round() as i32;
    let mut m = Maker { view, s, ops: Vec::new(), cells: Vec::new(), origin: (left, top), bottom: screen.bottom() };
    let cell_top = (HIGH - CELL) / 2.0;

    let mut x = 1.0 + END;
    m.cell(CellId::Start, x, CELL, CELL, 9.0, "Start".into(), view.start_open);
    // Align the visible ink, including the curved base. The transparent
    // padding in the Rocker icon rounds differently at fractional scales.
    let logo = view.look.start_icon((29.0 * s).round().max(1.0) as u32);
    let mut rows = logo.pixels.chunks_exact(logo.wide as usize * 4);
    let ink = |row: &[u8]| row.chunks_exact(4).any(|pixel| pixel[3] >= 128);
    let top = rows.clone().position(ink).unwrap_or(0);
    let bottom = rows.rposition(ink).map_or(logo.tall as usize, |last| last + 1);
    let side = (bottom - top) as f32;
    let square = (11. * s).round();
    let pitch = side - square;
    let mark_left = ((x + CELL / 2.) * s - side / 2.).round();
    let first = ((cell_top + 5.) * s).round() + top as f32;
    for dx in [0., pitch] {
        for dy in [0., pitch] {
            m.ops.push(Op::Round { x: mark_left + dx, y: first + dy, w: square, h: square, r: (2. * s).round(), colour: look.ink });
        }
    }
    x += CELL + BETWEEN;
    let state = if view.rocker_front { ", in front" } else if view.rocker_open { ", open" } else { ", not open" };
    m.cell(CellId::Rocker, x, CELL, CELL, 9.0, format!("Rocker app{state}"), view.rocker_front);
    if view.rocker_open {
        let (mw, colour) = if view.rocker_front { (27., look.ink) } else { (12., look.soft) };
        m.ops.push(Op::Round { x: (x + (CELL - mw) / 2.) * s, y: (cell_top + CELL + 1.) * s, w: mw * s, h: (2. * s).round(), r: s, colour });
    }
    m.face(&Face::Real(logo), x + 5.0, cell_top + 5.0, 29.0, true);
    x += CELL + BETWEEN + 6.0;
    m.ops.push(Op::Round { x: x * s, y: (HIGH - 27.0) / 2.0 * s, w: s.max(1.0).round(), h: 27.0 * s, r: 0.0, colour: look.line });
    x += 1.0 + 6.0 + BETWEEN;

    for &i in &shown {
        let a = &view.apps[i];
        let named = names && a.wants;
        let w = if named { named_wide(a) } else { CELL };
        m.cell(CellId::App(i), x, w, CELL, 9.0, app_name(a), a.front);
        if a.wants {
            m.ops.push(Op::Ring { x: x * s, y: cell_top * s, w: w * s, h: CELL * s, r: 9.0 * s, width: 2.0 * s, colour: look.edge });
        }
        let icon_x = if named { x + 6.0 } else { x + (CELL - ICON) / 2.0 };
        m.face(&a.face, icon_x, cell_top + (CELL - ICON) / 2.0, ICON, false);
        if named {
            m.words(&a.name, x + 6.0 + ICON + 8.0, HIGH / 2.0, name_px, true, look.hot_text);
        }
        // The mark under it: short for open, long in ink for the one in front, long in the accent when it wants him.
        let mark = if a.wants {
            Some((27.0, look.edge))
        } else if a.front {
            Some((27.0, look.ink))
        } else if a.open() {
            Some((12.0, look.soft))
        } else {
            None
        };
        if let Some((mw, colour)) = mark {
            m.ops.push(Op::Round { x: (x + (w - mw) / 2.0) * s, y: (cell_top + CELL + 1.0) * s, w: mw * s, h: (2.0 * s).round(), r: s, colour });
        }
        x += w + BETWEEN;
    }
    if !more.is_empty() {
        let wants = more.iter().any(|&i| view.apps[i].wants);
        let text = format!("+{}", more.len());
        let name = if more.len() == 1 { "1 more app".to_string() } else { format!("{} more apps", more.len()) } + if wants { ", one wants you" } else { "" };
        m.cell(CellId::More, x, CELL, CELL, 9.0, name, true);
        if wants {
            m.ops.push(Op::Ring { x: x * s, y: cell_top * s, w: CELL * s, h: CELL * s, r: 9.0 * s, width: 2.0 * s, colour: look.edge });
        }
        let tw = measure.width(&text, name_px * s, true) / s;
        m.words(&text, x + (CELL - tw) / 2.0, HIGH / 2.0, name_px, true, look.ink);
    }
    (piece(view, screen, left, wide, m), more)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::look::{Look, Theme};
    use crate::model::{Status, TextSize, Win};

    /// Every letter is half its size wide, which is near enough to Barlow to test the sums.
    pub struct Half;
    impl Measure for Half {
        fn width(&self, text: &str, px: f32, _bold: bool) -> f32 {
            (text.chars().count() as f32 * px * 0.5).ceil()
        }
    }

    pub const SCREEN: Rect = Rect::new(0, 0, 2560, 1440);

    pub fn app(name: &str, windows: usize) -> App {
        App {
            key: format!("made.{name}"),
            name: name.into(),
            face: Face::Blank,
            pinned: false,
            windows: (0..windows).map(|i| Win { id: i as isize + 1, title: format!("{name} {i}") }).collect(),
            front: false,
            wants: false,
        }
    }

    pub fn view(apps: Vec<App>) -> View {
        View {
            apps,
            status: Status {
                mic: Mic::Listening { app: "Chatter".into(), face: Face::Ours(Mark::Terminal), more: 0 },
                net: Net::Wired,
                net_words: "Ethernet, connected".into(),
                sound_words: "Speakers, 72".into(),
                sound_muted: false,
                time: "2:45 PM".into(),
                date: "Sat, Dec 26".into(),
                date_long: "Saturday, December 26, 2026".into(),
            },
            look: Look::of(Theme::DrumMachine, false),
            scale: 1.0,
            text: TextSize::Normal,
            pointer: None,
            pressed: None,
            start_open: false,
            rocker_open: false,
            rocker_front: false,
            solid: false,
        }
    }

    #[test]
    fn both_marks_share_the_same_rendered_top_and_bottom_rows() {
        let words = crate::draw::Words::new();
        for scale in [1., 1.25, 1.5, 2.] {
            for solid in [false, true] {
                let mut v = view(vec![]);
                v.scale = scale;
                v.solid = solid;
                let apps = lay_out(&v, SCREEN, &words).apps;
                let ink: Vec<_> = apps.ops.iter().filter(|op| match op {
                    Op::Round { colour, .. } => *colour == v.look.ink,
                    Op::Picture { .. } => true,
                    _ => false,
                }).cloned().collect();
                assert_eq!(ink.len(), 5);
                let marks = crate::draw::render(&ink, apps.at.w, apps.at.h, &words);
                let edges = |i: usize| {
                    let cell = apps.cells[i].at;
                    let mut pixels = Vec::new();
                    for y in 0..apps.at.h {
                        for x in cell.x - apps.at.x..cell.right() - apps.at.x {
                            if marks.px[(y * apps.at.w + x) as usize] >> 24 >= 128 { pixels.push((x, y)); }
                        }
                    }
                    let left = pixels.iter().map(|p| p.0).min().unwrap();
                    let right = pixels.iter().map(|p| p.0).max().unwrap();
                    (pixels.first().unwrap().1, pixels.last().unwrap().1, right - left + 1)
                };
                let (a, b, width) = edges(0);
                let (c, d, _) = edges(1);
                assert_eq!((a, b), (c, d), "scale {scale}, solid {solid}");
                assert_eq!(width, b - a + 1);
                if scale == 1. { assert_eq!(width, 25); }
            }
        }
    }

    #[test]
    fn solid_keeps_the_centres_and_fills_every_edge() {
        for theme in Theme::ALL {
            for light in [false, true] {
                for scale in [1., 1.25, 1.5, 1.75, 2.] {
                    for text in [TextSize::Normal, TextSize::Large, TextSize::Largest] {
                        let mut v = view(vec![app("One", 2)]);
                        v.look = Look::of(theme, light);
                        v.scale = scale;
                        v.text = text;
                        let original = lay_out(&v, SCREEN, &Half);
                        v.solid = true;
                        let l = lay_out(&v, SCREEN, &Half);
                        assert_eq!(l.apps.at.x, 0);
                        assert_eq!(l.apps.at.right(), l.status.at.x);
                        assert_eq!(l.status.at.right(), SCREEN.right());
                        assert_eq!(l.cell_at(0, 1439).unwrap().id, CellId::Start);
                        assert_eq!(l.cell_at(2559, 1439).unwrap().id, CellId::Clock);
                        for piece in [&l.apps, &l.status] {
                            assert_eq!(piece.at.bottom(), SCREEN.bottom());
                            assert_eq!(piece.at.h, (STRIP * scale).round() as i32);
                            assert!(matches!(piece.ops[0], Op::Round { r: 0., colour, .. } if colour == v.look.panel));
                            for c in &piece.cells {
                                assert_eq!(c.at.x, original.cell(c.id).unwrap().at.x);
                                assert_eq!(l.cell_at(c.at.x, 1439).unwrap().id, c.id);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_apps_piece_is_119_and_43_for_each_icon() {
        for n in [0, 1, 6, 15] {
            let v = view((0..n).map(|i| app(&format!("App {i}"), 1)).collect());
            let l = lay_out(&v, SCREEN, &Half);
            assert_eq!(l.apps.at.w as f32, apps_width(n), "{n} icons");
            assert_eq!(l.apps.at.h, 51);
            assert_eq!(l.apps.at.bottom(), 1440 - 10, "10 above the bottom edge");
            assert_eq!(l.apps.at.x + l.apps.at.w / 2, 1280, "centred");
        }
    }

    #[test]
    fn cells_are_39_square_4_apart_and_start_10_in() {
        let l = lay_out(&view(vec![app("One", 1), app("Two", 0)]), SCREEN, &Half);
        let c = &l.apps.cells;
        assert_eq!(c[0].id, CellId::Start);
        assert_eq!((c[0].at.x - l.apps.at.x, c[0].at.y - l.apps.at.y, c[0].at.w, c[0].at.h), (10, 6, 39, 39));
        assert_eq!(c[2].at.x - c[1].at.right(), 4 + 6 + 1 + 6 + 4, "the line between Start and the apps, with 6 each side");
        assert_eq!(c[1].at.x - c[0].at.right(), 4);
        assert_eq!(c[1].id, CellId::Rocker);
        assert_eq!(c[3].at.x - c[2].at.right(), 4);
        assert_eq!(l.apps.at.right() - c[3].at.right(), 10);
    }

    #[test]
    fn a_press_counts_down_to_the_bottom_edge_of_the_screen() {
        let l = lay_out(&view(vec![app("One", 1)]), SCREEN, &Half);
        for c in l.apps.cells.iter().chain(&l.status.cells) {
            assert_eq!(c.press.bottom(), 1440, "{:?}", c.id);
            assert_eq!((c.press.x, c.press.w, c.press.y), (c.at.x, c.at.w, c.at.y));
        }
        let one = l.cell(CellId::App(0)).unwrap();
        assert_eq!(l.cell_at(one.at.x + 5, 1439).map(|c| c.id), Some(CellId::App(0)), "the very last row of the screen");
        assert_eq!(l.cell_at(one.at.x - 3, 1439), None, "between two cells belongs to the desktop");
        assert_eq!(l.cell_at(l.apps.at.right() + 40, 1400), None, "beside the pieces belongs to the desktop");
        assert_eq!(l.apps.window.bottom(), 1440);
    }

    #[test]
    fn the_status_piece_is_10_from_the_right_and_as_wide_as_whats_in_it() {
        let mut v = view(vec![]);
        let listening = lay_out(&v, SCREEN, &Half).status;
        assert_eq!(listening.at.right(), 2560 - 10);
        assert_eq!(listening.at.bottom(), 1440 - 10);
        v.status.mic = Mic::Quiet;
        let quiet = lay_out(&v, SCREEN, &Half).status;
        assert_eq!(listening.at.w - quiet.at.w, 23, "the listening app's icon and its gap");
        let ids: Vec<CellId> = quiet.cells.iter().map(|c| c.id).collect();
        assert_eq!(ids, [CellId::Arrow, CellId::Quick, CellId::Bell, CellId::Clock]);
        for c in &quiet.cells[..3] {
            assert_eq!((c.at.w, c.at.h, c.at.y - quiet.at.y), (if c.id == CellId::Quick { 104 } else { 32 }, 32, 10));
        }
        // 2 for the border, 18 inside the ends, five cells of 32, five gaps of 4, and the clock.
        let words = Half.width("Sat, Dec 26", 12.0, false).max(Half.width("2:45 PM", 13.0, true));
        assert_eq!(quiet.at.w as f32, 2.0 + 18.0 + 5.0 * 32.0 + 5.0 * 4.0 + 9.0 + words + 8.0);
    }

    #[test]
    fn only_words_grow_with_the_text_size() {
        let mut v = view(vec![app("One", 1)]);
        let normal = lay_out(&v, SCREEN, &Half);
        v.text = TextSize::Largest;
        let largest = lay_out(&v, SCREEN, &Half);
        assert_eq!(largest.apps.at, normal.apps.at, "the apps piece and its icons keep their size");
        assert_eq!(largest.status.at.h, 51);
        assert!(largest.status.at.w > normal.status.at.w, "the status piece gets wider");
        assert_eq!(largest.status.cells[0].at.w, 32);
    }

    #[test]
    fn everything_is_multiplied_by_the_screens_scaling() {
        let mut v = view(vec![app("One", 1), app("Two", 1)]);
        v.scale = 1.5;
        let l = lay_out(&v, Rect::new(0, 0, 3840, 2160), &Half);
        assert_eq!(l.apps.at.h, 77);
        assert_eq!(l.apps.at.w, (apps_width(2) * 1.5).round() as i32);
        assert_eq!(l.apps.at.bottom(), 2160 - 15);
        assert_eq!(l.apps.cells[0].at.w, 59);
    }

    #[test]
    fn forty_one_icons_fit_on_his_screen_and_then_the_last_cell_counts() {
        struct Design;
        impl Measure for Design {
            fn width(&self, text: &str, _px: f32, _bold: bool) -> f32 {
                if text.starts_with('+') { 20.0 } else { 69.0 }
            }
        }
        let fits = |n: usize| lay_out(&view((0..n).map(|i| app(&format!("App {i}"), 1)).collect()), SCREEN, &Design);
        assert_eq!(fits(0).status.at.w, 309);
        let l = fits(41);
        assert!(l.more.is_empty());
        assert!(l.status.at.x - l.apps.at.right() >= 15);
        let l = fits(42);
        assert_eq!(l.more.len(), 2, "40 apps and the cell that says +2");
        let l = fits(45);
        assert_eq!(l.more, [40, 41, 42, 43, 44]);
        assert_eq!(l.apps.cells.len(), 2 + 40 + 1);
        assert_eq!(l.apps.cells.last().unwrap().id, CellId::More);
        assert_eq!(l.apps.cells.last().unwrap().name, "5 more apps");
        assert_eq!(l.apps.at.w as f32, apps_width(41), "icons never shrink: the row is 41 cells");
        assert!(l.status.at.x - l.apps.at.right() >= 15);
    }

    #[test]
    fn pinned_apps_and_the_one_in_front_are_never_in_the_list() {
        let mut apps: Vec<App> = (0..10).map(|i| app(&format!("App {i}"), 1)).collect();
        apps[8].pinned = true;
        apps[9].front = true;
        let (shown, more) = choose(&apps, 5);
        assert_eq!(shown, [0, 1, 8, 9], "four apps and the +N cell: the pinned one, and the one in front in the last place");
        assert_eq!(more, [2, 3, 4, 5, 6, 7]);
        let (shown, more) = choose(&apps, 10);
        assert_eq!((shown.len(), more.len()), (10, 0), "all ten fit in ten cells");
    }

    #[test]
    fn an_app_that_wants_him_shows_its_name_until_theres_no_room() {
        let mut apps: Vec<App> = (0..6).map(|i| app(&format!("App {i}"), 1)).collect();
        apps[3].wants = true;
        let l = lay_out(&view(apps.clone()), SCREEN, &Half);
        let named = l.cell(CellId::App(3)).unwrap();
        assert!(named.at.w > 39, "its name is beside its icon");
        assert!(l.apps.ops.iter().any(|o| matches!(o, Op::Words { text, .. } if text == "App 3")));
        assert!(l.apps.ops.iter().any(|o| matches!(o, Op::Ring { width, .. } if *width == 2.0)), "and a 2 wide outline");
        // With the row nearly full, the name goes and the outline stays.
        let mut many: Vec<App> = (0..41).map(|i| app(&format!("App {i}"), 1)).collect();
        many[3].wants = true;
        let l = lay_out(&view(many), SCREEN, &Half);
        assert_eq!(l.cell(CellId::App(3)).unwrap().at.w, 39);
        assert!(l.more.is_empty());
        assert!(l.apps.ops.iter().any(|o| matches!(o, Op::Ring { width, .. } if *width == 2.0)));
        assert!(!l.apps.ops.iter().any(|o| matches!(o, Op::Words { text, .. } if text == "App 3")));
    }

    #[test]
    fn the_cell_that_counts_is_outlined_when_one_behind_it_wants_him() {
        let mut apps: Vec<App> = (0..46).map(|i| app(&format!("App {i}"), 1)).collect();
        apps[45].wants = true;
        let l = lay_out(&view(apps), SCREEN, &Half);
        assert!(l.more.contains(&45));
        assert!(l.cell(CellId::More).unwrap().name.ends_with("one wants you"));
    }

    #[test]
    fn every_cell_has_a_name_a_screen_reader_can_say() {
        let mut apps = vec![app("Paint", 3), app("Notes", 0), app("Mail", 1)];
        apps[0].front = true;
        apps[2].wants = true;
        let l = lay_out(&view(apps), SCREEN, &Half);
        let names: Vec<&str> = l.apps.cells.iter().chain(&l.status.cells).map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Start",
                "Rocker app, not open",
                "Paint, 3 windows, in front",
                "Notes, not open",
                "Mail, wants you",
                "Show hidden icons",
                "Quick controls. Chatter is listening. Ethernet, connected. Speakers, 72",
                "Notifications",
                "2:45 PM, Saturday, December 26, 2026"
            ]
        );
    }

    #[test]
    fn the_whole_group_has_one_hit_target_and_highlight() {
        let mut v = view(vec![]);
        v.pointer = Some(CellId::Quick);
        for solid in [false, true] {
            v.solid = solid;
            for mic in [Mic::Muted, Mic::Quiet, Mic::Discord("You were muted in Discord".into()), Mic::Unknown, v.status.mic.clone()] {
                v.status.mic = mic;
                v.status.net = Net::None;
                v.status.sound_muted = true;
                let l = lay_out(&v, SCREEN, &Half);
                let q = l.cell(CellId::Quick).unwrap();
                for x in q.at.x..q.at.right() {
                    assert_eq!(l.cell_at(x, 1439).unwrap().id, CellId::Quick);
                }
                assert!(l.status.ops.iter().any(|op| matches!(op, Op::Round { w, colour, .. } if *colour == v.look.ctl && *w == q.at.w as f32)));
                assert!(l.status.ops.iter().filter(|op| matches!(op, Op::Mark { crossed: Some(_), .. })).count() >= 2);
            }
        }
    }

    #[test]
    fn the_mic_says_what_it_knows_and_never_guesses_safe() {
        assert_eq!(mic_words(&Mic::Quiet), "Mic: nobody is listening");
        assert_eq!(mic_words(&Mic::Discord("You're muted in Discord".into())), "You're muted in Discord");
        assert_eq!(mic_words(&Mic::Muted), "Mic is muted");
        assert_eq!(mic_words(&Mic::Unknown), "Mic: can't tell if it's muted");
        assert_eq!(mic_words(&Mic::Listening { app: "Chatter".into(), face: Face::Blank, more: 1 }), "Chatter and 1 more are listening");
        // When it can't be read, the mic is drawn in the warning colour, the same as when it's on.
        let mut v = view(vec![]);
        v.status.mic = Mic::Unknown;
        let bad = v.look.bad;
        let l = lay_out(&v, SCREEN, &Half);
        assert!(l.status.ops.iter().any(|o| matches!(o, Op::Mark { parts, .. } if parts[0].colour == bad)));
    }
}
