use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SetForegroundWindow, ShowWindow, SW_SHOW};

use crate::actions::Action;
use crate::draw::{self, Glass, Measure, Op, Words};
use crate::look::Tint;
use crate::model::{Face, Rect, View};
use crate::names::{Named, Sheet};
use crate::show;

#[path = "taskbar_menu.rs"]
mod taskbar_menu;

pub struct Row {
    pub id: String,
    pub text: String,
    pub face: Option<Face>,
    pub action: Option<Action>,
    pub close: Option<Action>,
    pub preview: Option<isize>,
    pub wants: bool,
}

impl Row {
    pub fn new(id: &str, text: impl Into<String>, action: Option<Action>) -> Self {
        Self { id: id.into(), text: text.into(), face: None, action, close: None, preview: None, wants: false }
    }
}

pub struct Card {
    pub title: String,
    pub rows: Vec<Row>,
    pub previews: bool,
    pub active: bool,
    pub anchor: Rect,
}

struct Hit {
    at: Rect,
    number: i32,
    id: String,
    name: String,
    action: Action,
}

struct Thumb(isize);

impl Drop for Thumb {
    fn drop(&mut self) {
        // Safety: the thumbnail was registered by this card.
        unsafe { let _ = DwmUnregisterThumbnail(self.0); }
    }
}

pub struct Popup {
    pub glass: Glass,
    pub card: Card,
    pub switch_error: Option<(usize, &'static str)>,
    pub at: Rect,
    first: usize,
    count: usize,
    chosen: Option<String>,
    hits: Vec<Hit>,
    thumbs: Vec<Thumb>,
}

impl Popup {
    pub fn open(class: &str, card: Card) -> Option<Self> {
        let glass = Glass::make_activatable(class, "Rocker dock: card", card.active)?;
        Some(Self { glass, card, switch_error: None, at: Rect::default(), first: 0, count: 0, chosen: None, hits: Vec::new(), thumbs: Vec::new() })
    }

    pub fn show(&self) {
        if self.card.active {
            // Safety: activation is for a menu expressly opened by the user, and only targets our own window.
            unsafe {
                let _ = ShowWindow(self.glass.hwnd(), SW_SHOW);
                let _ = SetForegroundWindow(self.glass.hwnd());
            }
        } else {
            self.glass.show();
        }
    }

    pub fn action(&self, pos: (i32, i32)) -> Option<Action> {
        self.hits.iter().rev().find(|hit| hit.at.holds(pos.0 - self.at.x, pos.1 - self.at.y)).map(|hit| hit.action.clone())
    }

    pub fn invoke(&self, id: i32) -> Option<Action> {
        self.hits.iter().find(|hit| hit.number == id).map(|hit| hit.action.clone())
    }

    pub fn hover(&mut self, pos: (i32, i32)) -> bool {
        let at = (pos.0 - self.at.x, pos.1 - self.at.y);
        let key = self.hits.iter().rev().find(|hit| hit.at.holds(at.0, at.1)).map(|hit| hit.id.trim_end_matches(":close").to_owned());
        if key.is_some() && self.chosen == key {
            return false;
        }
        if key.is_none() && self.chosen.is_none() {
            return false;
        }
        self.chosen = key;
        true
    }

    pub fn scroll(&mut self, by: i32) -> bool {
        let first = self.first.saturating_add_signed(by as isize).min(self.card.rows.len().saturating_sub(self.count));
        if first == self.first {
            return false;
        }
        self.first = first;
        self.chosen = None;
        true
    }

    pub fn step(&mut self, by: i32) {
        let from = self.chosen.as_ref().and_then(|key| self.card.rows.iter().position(|row| &row.id == key));
        if self.card.rows.is_empty() {
            return;
        }
        let next = from.map_or(if by < 0 { self.card.rows.len() - 1 } else { 0 }, |i| i.saturating_add_signed(by as isize).min(self.card.rows.len() - 1));
        if next < self.first {
            self.first = next;
        } else if next >= self.first + self.count {
            self.first = next + 1 - self.count;
        }
        self.chosen = Some(self.card.rows[next].id.clone());
    }

    pub fn chosen(&self, close: bool) -> Option<Action> {
        let key = self.chosen.as_ref()?;
        let row = self.card.rows.iter().find(|row| &row.id == key)?;
        if close { row.close.clone() } else { row.action.clone() }
    }

    pub fn draw(&mut self, view: &View, screen: Rect, words: &Words, press: Rc<dyn Fn(i32)>) {
        let s = view.scale;
        let text = s * view.text.times();
        let look = view.look;
        let len = self.card.rows.len();
        let pad = (8.0 * s).round() as i32;
        let gutter = (14.0 * s).round() as i32;
        let space = (screen.w - 2 * gutter).max(1);
        let card_top = if self.card.title.is_empty() { 0 } else { (32.0 * text).round() as i32 };
        let available_height = (self.card.anchor.y - screen.y - gutter - pad * 3 - card_top).max(1);
        let previews = self.card.previews && len > 0 && len <= 6
            && space >= len as i32 * (180.0 * s) as i32
            && available_height >= (146.0 * s + 30.0 * text) as i32;
        let row_height = (if self.card.rows.is_empty() { 0.0 } else { 42.0 * text }).round() as i32;
        let switches = len == 3 && self.card.rows[0].id == "running-now";
        let (w, h, column, preview_height) = if switches {
            self.count = len;
            self.first = 0;
            let (w, h) = self.menu_size(view, words, space);
            (w, h, 0, 0)
        } else if previews {
            let col = ((256.0 * s).round() as i32).min((space - (len as i32 + 1) * pad) / len as i32);
            let preview = col * 9 / 16;
            self.count = len;
            self.first = 0;
            (len as i32 * col + (len as i32 + 1) * pad, card_top + preview + (30.0 * text).round() as i32 + 2 * pad, col, preview)
        } else {
            self.count = if len == 0 { 0 } else { ((available_height / row_height).max(1) as usize).min(12).min(len) };
            self.first = self.first.min(len.saturating_sub(self.count));
            let widest = self.card.rows.iter().map(|r| words.width(&r.text, 16.0 * text, false)).fold(words.width(&self.card.title, 17.0 * text, true), f32::max);
            let extra = if self.card.rows.iter().any(|row| row.face.is_some() || row.close.is_some()) { 92.0 } else { 36.0 };
            let w = ((widest + extra * s).ceil() as i32).clamp((120.0 * s).round().min(space as f32) as i32, space.min((420.0 * s).round() as i32));
            let h = if len == 0 { (38.0 * text).round() as i32 } else { card_top + row_height * self.count as i32 + 2 * pad };
            (w, h, w - pad * 2, 0)
        };
        let x = (self.card.anchor.x + self.card.anchor.w / 2 - w / 2).clamp(screen.x + gutter, (screen.right() - gutter - w).max(screen.x + gutter));
        let y = (self.card.anchor.y - pad - h).max(screen.y);
        self.at = Rect::new(x, y, w, h);
        self.hits.clear();
        self.thumbs.clear();
        let mut thumbnails = Vec::new();
        let mut ops = vec![
            Op::Round { x: 0.0, y: 0.0, w: w as f32, h: h as f32, r: 14.0 * s, colour: look.panel },
            Op::Ring { x: 0.0, y: 0.0, w: w as f32, h: h as f32, r: 14.0 * s, width: s, colour: look.line },
        ];
        let caption = |text: &str, at: Rect, bold: bool, ops: &mut Vec<Op>| {
            let px = if bold { 17.0 } else { 16.0 } * view.scale * view.text.times();
            let mut label = text.to_owned();
            if words.width(&label, px, bold) > at.w as f32 {
                while !label.is_empty() && words.width(&format!("{label}…"), px, bold) > at.w as f32 {
                    label.pop();
                }
                label.push('…');
            }
            ops.push(Op::Words { text: label, x: at.x as f32, base: at.y as f32 + at.h as f32 * 0.5 + px * 0.33, px, bold, colour: look.ink });
        };
        if !self.card.title.is_empty() {
            caption(&self.card.title, Rect::new(2 * pad, 0, w - 4 * pad, if len == 0 { h } else { card_top + pad }), true, &mut ops);
        }
        if switches { self.switches(view, &mut ops); }
        for (i, row) in self.card.rows.iter().skip(self.first).take(if switches { 0 } else { self.count }).enumerate() {
            let number = 2 * (self.first + i) as i32;
            let at = if previews { Rect::new(pad + i as i32 * (column + pad), card_top + pad, column, h - card_top - 2 * pad) } else {
                Rect::new(pad, card_top + pad + i as i32 * row_height, column, row_height)
            };
            let over = self.chosen.as_ref() == Some(&row.id);
            let line = Rect::new(at.x, at.y + preview_height, at.w, at.h - preview_height);
            let mut offset = pad;
            if previews {
                let picture_at = Rect::new(at.x, at.y, at.w, preview_height);
                ops.push(Op::Round { x: at.x as f32, y: at.y as f32, w: at.w as f32, h: preview_height as f32, r: 0.0, colour: look.mat });
                if let Some(id) = row.preview {
                    // The compositor draws over our pixels. Keep the
                    // pointer outline outside the thumbnail.
                    let inset = (2.0 * s).round() as i32;
                    thumbnails.push((id, Rect::new(picture_at.x + inset, picture_at.y + inset,
                        picture_at.w - 2 * inset, picture_at.h - inset)));
                }
                if let Some(face) = &row.face {
                    // Windows draws the thumbnail over this icon when the source can be previewed.
                    let size = 48.0 * s;
                    icon(&mut ops, face, view, at.x as f32 + (at.w as f32 - size) / 2.0, at.y as f32 + (preview_height as f32 - size) / 2.0, size);
                }
            } else if let Some(face) = &row.face {
                let size = 28.0 * s;
                icon(&mut ops, face, view, (at.x + pad) as f32, at.y as f32 + (at.h as f32 - size) / 2.0, size);
                offset += size.round() as i32 + pad;
            }
            if over || row.wants {
                ops.push(Op::Ring { x: at.x as f32, y: at.y as f32, w: at.w as f32, h: at.h as f32, r: 8.0 * s, width: (2.0 * s).round(), colour: if row.wants { look.edge } else { look.ink } });
            }
            let close = row.close.as_ref().filter(|_| over);
            let close_width = close.map_or(0, |_| (30.0 * s).round() as i32);
            caption(&row.text, Rect::new(line.x + offset, line.y, line.w - offset - pad - close_width, line.h), false, &mut ops);
            if let Some(action) = &row.action {
                self.hits.push(Hit { at, number, id: row.id.clone(), name: row.text.clone(), action: action.clone() });
            }
            if let Some(action) = close {
                let at = Rect::new(line.right() - close_width, line.y, close_width, line.h);
                caption("×", Rect::new(at.x + pad, at.y, at.w - pad, at.h), false, &mut ops);
                self.hits.push(Hit { at, number: number + 1, id: format!("{}:close", row.id), name: format!("Close {}", row.text), action: action.clone() });
            }
        }
        let canvas = draw::render(&ops, w, h, words);
        if self.glass.present(&canvas, x, y) {
            for (id, rect) in thumbnails {
                let hwnd = HWND(id as *mut _);
                // Safety: reads the window without activating it. A missing window leaves the fallback icon.
                if let Some(thumb) = unsafe { (!IsIconic(hwnd).as_bool()).then(|| thumbnail(self.glass.hwnd(), hwnd, rect)).flatten() } {
                    self.thumbs.push(thumb);
                }
            }
        }
        let sheet = show::sheet_of(self.glass.0).unwrap_or_else(|| {
            let sheet = Rc::new(RefCell::new(Sheet::default()));
            show::add_sheet(self.glass.0, sheet.clone());
            sheet
        });
        *sheet.borrow_mut() = Sheet {
            window: self.glass.0, title: if self.card.title.is_empty() { "Rocker’s taskbar menu".into() } else { self.card.title.clone() },
            at: self.at, press: Some(press),
            cells: self.hits.iter().map(|hit| Named {
                id: hit.number, key: hit.id.clone(), name: hit.name.clone(),
                at: Rect::new(x + hit.at.x, y + hit.at.y, hit.at.w, hit.at.h),
            }).collect(),
        };
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        self.thumbs.clear();
        show::remove_sheet(self.glass.0);
        self.glass.destroy();
    }
}

fn icon(ops: &mut Vec<Op>, face: &Face, view: &View, x: f32, y: f32, size: f32) {
    match face {
        Face::Real(picture) => ops.push(Op::Picture { picture: picture.clone(), x, y, w: size, h: size }),
        Face::Ours(mark) => {
            let (parts, grid) = crate::look::mark(*mark, Tint::Two { lit: view.look.lit, body: view.look.body });
            ops.push(Op::Mark { parts, grid, x, y, size, fill: crate::look::fill_of(*mark), crossed: None });
        }
        Face::Blank => {}
    }
}

fn thumbnail(to: HWND, from: HWND, at: Rect) -> Option<Thumb> {
    // Safety: destination belongs to this process. The thumbnail is released with its card even on error.
    let thumb = Thumb(unsafe { DwmRegisterThumbnail(to, from).ok()? });
    let native = unsafe { DwmQueryThumbnailSourceSize(thumb.0).ok()? };
    if native.cx < 1 || native.cy < 1 { return None; }
    let scale = (at.w as f64 / native.cx as f64).min(at.h as f64 / native.cy as f64);
    let (w, h) = ((native.cx as f64 * scale).round() as i32, (native.cy as f64 * scale).round() as i32);
    let x = at.x + (at.w - w) / 2;
    let y = at.y + (at.h - h) / 2;
    let properties = DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_VISIBLE | DWM_TNP_RECTDESTINATION,
        rcDestination: RECT { left: x, top: y, right: x + w, bottom: y + h },
        fVisible: true.into(),
        ..Default::default()
    };
    unsafe { DwmUpdateThumbnailProperties(thumb.0, &properties).ok()?; }
    Some(thumb)
}
