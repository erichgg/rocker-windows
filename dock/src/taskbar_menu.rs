//! The two switches share the same place and state on every invocation.
//! Coordinates are logical pixels, with extra room for the text scale.
use super::{Hit, Popup};
use crate::{
    draw::{Measure, Op, Words},
    model::{Rect, View},
};

impl Popup {
    pub(super) fn menu_size(&self, view: &View, words: &Words, space: i32) -> (i32, i32) {
        let s = view.scale;
        let text = s * view.text.times();
        let widest = self
            .card
            .rows
            .iter()
            .map(|r| words.width(&r.text, 14.0 * text, r.id == "windows"))
            .fold(0.0, f32::max);
        let sub = (1..=2).filter_map(|i| self.note(i))
            .map(|note| words.width(note, 14.0 * text, false)).fold(0.0, f32::max);
        let w = (350.0 * s).max(widest.max(sub) + 114.0 * s);
        (space.min(w.ceil() as i32), (156.0 * text).round() as i32)
    }

    fn note(&self, row: usize) -> Option<&'static str> {
        if let Some((at, message)) = self.switch_error && at == row { return Some(message); }
        (row == 2).then_some("Turn off to bring Windows’ taskbar back")
    }

    pub(super) fn switches(&mut self, view: &View, ops: &mut Vec<Op>) {
        let s = view.scale;
        let text = s * view.text.times();
        let look = view.look;
        let width = self.at.w as f32 / s;
        let px = |n: f32| (s * n).round();
        let times = view.text.times();
        for (i, row) in self.card.rows.iter().enumerate() {
            let y = [7.0, 50.0, 97.0][i] * times;
            let h = [43.0, 46.0, 53.0][i] * times;
            let cy = (y + h / 2.0).round();
            let rect = Rect::new(
                px(6.0) as i32,
                px(y) as i32,
                px(width - 12.0) as i32,
                px(h) as i32,
            );
            if self.chosen.as_ref() == Some(&row.id) {
                ops.push(Op::Round {
                    x: rect.x as f32,
                    y: rect.y as f32,
                    w: rect.w as f32,
                    h: rect.h as f32,
                    r: px(8.0),
                    colour: look.ctl,
                });
            }
            let block = |x: f32, y: f32, w: f32, h: f32, r: f32, colour| Op::Round {
                x: px(x),
                y: px(y),
                w: px(w),
                h: px(h),
                r: px(r),
                colour,
            };
            let line = |x: f32, y: f32, w: f32, h: f32| Op::Ring {
                x: px(x),
                y: px(y),
                w: px(w),
                h: px(h),
                r: px(2.0),
                width: 1.5 * s,
                colour: look.ink,
            };
            match i {
                0 => ops.extend([
                    line(17.0, cy - 8.0, 18.0, 13.0),
                    block(25.0, cy + 4.0, 2.0, 4.0, 0.0, look.ink),
                    block(21.0, cy + 7.0, 10.0, 1.5, 0.0, look.ink),
                ]),
                1 => {
                    for x in [18.0, 27.0] {
                        for dy in [-8.0, 1.0] {
                            ops.push(line(x, cy + dy, 7.0, 7.0));
                        }
                    }
                }
                _ => ops.extend([
                    block(0.0, y - 1.0, width, 1.0, 0.0, look.line),
                    line(17.0, cy - 7.0, 18.0, 14.0),
                    block(17.0, cy - 3.0, 18.0, 1.5, 0.0, look.ink),
                    block(21.0, cy + 2.0, 10.0, 1.5, 0.0, look.ink),
                ]),
            }
            let words = |label: &str, dy: f32, bold: bool, colour| Op::Words {
                text: label.to_owned(),
                x: px(52.0),
                base: px(cy) + dy * text,
                px: 14.0 * text,
                bold,
                colour,
            };
            let note = self.note(i);
            ops.push(words(&row.text, if note.is_some() { -5.0 } else { 5.0 }, i == 2, look.ink));
            let mut name = row.text.clone();
            if let Some(detail) = note {
                ops.push(words(detail, 14.0, false, look.soft));
                name.push_str(", ");
                name.push_str(detail);
            }
            if i != 0 {
                let on = i == 2 || row.id == "always-on";
                let x = width - 53.0;
                ops.push(block(
                    x,
                    cy - 10.0,
                    38.0,
                    20.0,
                    10.0,
                    if on { look.edge } else { look.soft },
                ));
                ops.push(block(
                    x + if on { 19.0 } else { 3.0 },
                    cy - 8.0,
                    16.0,
                    16.0,
                    8.0,
                    if look.light { look.ink } else { look.mat },
                ));
                if i == 1 {
                    name.push_str(if on { ", on" } else { ", off" });
                }
            }
            if let Some(action) = row.action.clone() {
                self.hits.push(Hit {
                    at: rect,
                    number: 2 * i as i32,
                    id: row.id.clone(),
                    name,
                    action,
                });
            }
        }
    }
}
