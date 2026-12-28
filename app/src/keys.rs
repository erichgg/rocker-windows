//! The keyboard's keys: where each one is, what it's called, and its place in the grid the keyboard is painted by.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use crate::error::{Error, Result};
use crate::look::Colour;

pub const ROWS: usize = 6;
pub const COLUMNS: usize = 22;
/// One key and the room around it, in millimetres.
const U: f32 = 19.05;

/// Millimetres from the keyboard's corner, as in design/src/art.js.
pub struct Key {
    pub name: &'static str,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub row: usize,
    pub column: usize,
}

/// Everything on it, in one order for good: a painted keyboard is a list of colours in this order.
pub fn keys() -> &'static [Key] {
    static KEYS: OnceLock<Vec<Key>> = OnceLock::new();
    /// A name, its column in the grid, then its width, the gap before it, and its height, in keys. The columns are
    /// OpenRGB's for this keyboard. No name is only a space.
    type Row = &'static [(&'static str, usize, f32, f32, f32)];
    const LINES: [(f32, Row); ROWS] = [
        (17.0, &[
            ("Esc", 1, 1.0, 0.0, 1.0), ("F1", 3, 1.0, 1.0, 1.0), ("F2", 4, 1.0, 0.0, 1.0), ("F3", 5, 1.0, 0.0, 1.0),
            ("F4", 6, 1.0, 0.0, 1.0), ("F5", 7, 1.0, 0.5, 1.0), ("F6", 8, 1.0, 0.0, 1.0), ("F7", 9, 1.0, 0.0, 1.0),
            ("F8", 10, 1.0, 0.0, 1.0), ("F9", 11, 1.0, 0.5, 1.0), ("F10", 12, 1.0, 0.0, 1.0), ("F11", 13, 1.0, 0.0, 1.0),
            ("F12", 14, 1.0, 0.0, 1.0), ("Print Screen", 15, 1.0, 0.25, 1.0), ("Scroll Lock", 16, 1.0, 0.0, 1.0),
            ("Pause", 17, 1.0, 0.0, 1.0),
        ]),
        (42.0, &[
            ("`", 1, 1.0, 0.0, 1.0), ("1", 2, 1.0, 0.0, 1.0), ("2", 3, 1.0, 0.0, 1.0), ("3", 4, 1.0, 0.0, 1.0), ("4", 5, 1.0, 0.0, 1.0),
            ("5", 6, 1.0, 0.0, 1.0), ("6", 7, 1.0, 0.0, 1.0), ("7", 8, 1.0, 0.0, 1.0), ("8", 9, 1.0, 0.0, 1.0), ("9", 10, 1.0, 0.0, 1.0),
            ("0", 11, 1.0, 0.0, 1.0), ("-", 12, 1.0, 0.0, 1.0), ("=", 13, 1.0, 0.0, 1.0), ("Backspace", 14, 2.0, 0.0, 1.0),
            ("Insert", 15, 1.0, 0.25, 1.0), ("Home", 16, 1.0, 0.0, 1.0), ("Page Up", 17, 1.0, 0.0, 1.0),
            ("Num Lock", 18, 1.0, 0.25, 1.0), ("Num /", 19, 1.0, 0.0, 1.0), ("Num *", 20, 1.0, 0.0, 1.0), ("Num -", 21, 1.0, 0.0, 1.0),
        ]),
        (42.0 + U, &[
            ("Tab", 1, 1.5, 0.0, 1.0), ("Q", 2, 1.0, 0.0, 1.0), ("W", 3, 1.0, 0.0, 1.0), ("E", 4, 1.0, 0.0, 1.0), ("R", 5, 1.0, 0.0, 1.0),
            ("T", 6, 1.0, 0.0, 1.0), ("Y", 7, 1.0, 0.0, 1.0), ("U", 8, 1.0, 0.0, 1.0), ("I", 9, 1.0, 0.0, 1.0), ("O", 10, 1.0, 0.0, 1.0),
            ("P", 11, 1.0, 0.0, 1.0), ("[", 12, 1.0, 0.0, 1.0), ("]", 13, 1.0, 0.0, 1.0), ("\\", 14, 1.5, 0.0, 1.0),
            ("Delete", 15, 1.0, 0.25, 1.0), ("End", 16, 1.0, 0.0, 1.0), ("Page Down", 17, 1.0, 0.0, 1.0),
            ("Num 7", 18, 1.0, 0.25, 1.0), ("Num 8", 19, 1.0, 0.0, 1.0), ("Num 9", 20, 1.0, 0.0, 1.0), ("Num +", 21, 1.0, 0.0, 2.0),
        ]),
        (42.0 + 2.0 * U, &[
            ("Caps Lock", 1, 1.75, 0.0, 1.0), ("A", 2, 1.0, 0.0, 1.0), ("S", 3, 1.0, 0.0, 1.0), ("D", 4, 1.0, 0.0, 1.0),
            ("F", 5, 1.0, 0.0, 1.0), ("G", 6, 1.0, 0.0, 1.0), ("H", 7, 1.0, 0.0, 1.0), ("J", 8, 1.0, 0.0, 1.0), ("K", 9, 1.0, 0.0, 1.0),
            ("L", 10, 1.0, 0.0, 1.0), (";", 11, 1.0, 0.0, 1.0), ("'", 12, 1.0, 0.0, 1.0), ("Enter", 14, 2.25, 0.0, 1.0),
            ("", 0, 3.0, 0.25, 1.0), ("Num 4", 18, 1.0, 0.25, 1.0), ("Num 5", 19, 1.0, 0.0, 1.0), ("Num 6", 20, 1.0, 0.0, 1.0),
        ]),
        (42.0 + 3.0 * U, &[
            ("Left Shift", 1, 2.25, 0.0, 1.0), ("Z", 3, 1.0, 0.0, 1.0), ("X", 4, 1.0, 0.0, 1.0), ("C", 5, 1.0, 0.0, 1.0),
            ("V", 6, 1.0, 0.0, 1.0), ("B", 7, 1.0, 0.0, 1.0), ("N", 8, 1.0, 0.0, 1.0), ("M", 9, 1.0, 0.0, 1.0), (",", 10, 1.0, 0.0, 1.0),
            (".", 11, 1.0, 0.0, 1.0), ("/", 12, 1.0, 0.0, 1.0), ("Right Shift", 14, 2.75, 0.0, 1.0), ("", 0, 1.0, 0.25, 1.0),
            ("Up", 16, 1.0, 0.0, 1.0), ("", 0, 1.0, 0.0, 1.0), ("Num 1", 18, 1.0, 0.25, 1.0), ("Num 2", 19, 1.0, 0.0, 1.0),
            ("Num 3", 20, 1.0, 0.0, 1.0), ("Num Enter", 21, 1.0, 0.0, 2.0),
        ]),
        (42.0 + 4.0 * U, &[
            ("Left Ctrl", 1, 1.25, 0.0, 1.0), ("Win", 2, 1.25, 0.0, 1.0), ("Left Alt", 3, 1.25, 0.0, 1.0), ("Space", 7, 6.25, 0.0, 1.0),
            ("Right Alt", 11, 1.25, 0.0, 1.0), ("Fn", 12, 1.25, 0.0, 1.0), ("Menu", 13, 1.25, 0.0, 1.0), ("Right Ctrl", 14, 1.25, 0.0, 1.0),
            ("Left", 15, 1.0, 0.25, 1.0), ("Down", 16, 1.0, 0.0, 1.0), ("Right", 17, 1.0, 0.0, 1.0), ("Num 0", 19, 2.0, 0.25, 1.0),
            ("Num .", 20, 1.0, 0.0, 1.0),
        ]),
    ];
    KEYS.get_or_init(|| {
        let names = ["M1", "M2", "M3", "M4", "M5"].into_iter().enumerate();
        let mut all: Vec<Key> =
            names.map(|(i, name)| Key { name, x: 7.0, y: 42.0 + i as f32 * U, w: U, h: U, row: i + 1, column: 0 }).collect();
        all.push(Key { name: "M6", x: 7.0, y: 17.0, w: U, h: U, row: 0, column: 0 });
        for (row, (y, line)) in LINES.into_iter().enumerate() {
            let mut x = 31.0;
            for &(name, column, w, gap, h) in line {
                x += gap * U;
                if !name.is_empty() {
                    all.push(Key { name, x, y, w: w * U, h: h * U, row, column });
                }
                x += w * U;
            }
        }
        all
    })
}

/// The key an arrow leads to: the nearest one straight that way, or when there's none, the nearest off to the side. It stays
/// where it is when there's nothing that way.
pub fn beside(at: usize, right: i32, down: i32) -> usize {
    let keys = keys();
    let from = &keys[at.min(keys.len() - 1)];
    // Keys in two rows touch, so they have to share more than an edge.
    let shares = |a: f32, a_long: f32, b: f32, b_long: f32| (a + a_long).min(b + b_long) - a.max(b) > 1.0;
    let far = |k: &Key| {
        let (x, y) = (k.x + k.w / 2.0 - from.x - from.w / 2.0, k.y + k.h / 2.0 - from.y - from.h / 2.0);
        let (ahead, off, straight) = if down == 0 {
            (x * right as f32, y, shares(from.y, from.h, k.y, k.h))
        } else {
            (y * down as f32, x, shares(from.x, from.w, k.x, k.w))
        };
        // Beside a key twice as tall there are middles half a key further down, and those aren't below it. Between two that
        // are as near as each other, it's the left one.
        (ahead > if straight { 1.0 } else { U * 0.75 }).then_some((!straight, ahead + if straight { 0.1 } else { 2.0 } * off.abs() + k.x * 0.0001))
    };
    let all = keys.iter().enumerate().filter_map(|(i, k)| Some((i, far(k)?)));
    all.min_by(|(_, a), (_, b)| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))).map_or(at, |(i, _)| i)
}

/// The groups that can be painted at once.
pub const GROUPS: [&str; 5] = ["WASD", "Arrows", "F keys", "Number pad", "All keys"];

pub fn group(name: &str) -> Vec<usize> {
    let is = |k: &Key| match name {
        "WASD" => ["W", "A", "S", "D"].contains(&k.name),
        "Arrows" => ["Up", "Down", "Left", "Right"].contains(&k.name),
        "F keys" => k.name.len() > 1 && k.name[1..].parse::<u8>().is_ok() && k.name.starts_with('F'),
        "Number pad" => k.name.starts_with("Num "),
        _ => name == "All keys",
    };
    keys().iter().enumerate().filter(|(_, k)| is(k)).map(|(i, _)| i).collect()
}

/// A colour for each key, or None for a dark one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Painting(Vec<Option<Colour>>);

impl Default for Painting {
    fn default() -> Painting {
        Painting(vec![None; keys().len()])
    }
}

impl Painting {
    pub fn all(c: Colour) -> Painting {
        Painting(vec![Some(c); keys().len()])
    }

    pub fn get(&self, key: usize) -> Option<Colour> {
        self.0[key]
    }

    /// Black is the same as dark.
    pub fn set(&mut self, which: &[usize], c: Option<Colour>) {
        let c = c.filter(|c| *c != Colour(0, 0, 0));
        which.iter().for_each(|&i| self.0[i] = c);
    }

    pub fn map(&self, change: impl Fn(Colour) -> Colour) -> Painting {
        Painting(self.0.iter().map(|c| c.map(&change)).collect())
    }

    /// The most used colour, or black when every key is dark.
    pub fn most(&self) -> Colour {
        let mut counts = BTreeMap::new();
        self.0.iter().flatten().for_each(|c| *counts.entry(*c).or_insert(0) += 1);
        counts.into_iter().max_by_key(|(_, n)| *n).map_or(Colour(0, 0, 0), |(c, _)| c)
    }

    /// The colour of the keys he's most likely to have picked out, if they aren't the same as the rest.
    pub fn accent(&self) -> Option<Colour> {
        let most = self.most();
        group("WASD").into_iter().map(|i| self.0[i].unwrap_or(Colour(0, 0, 0))).chain(self.0.iter().flatten().copied()).find(|c| *c != most)
    }

    /// The bytes for each row of the keyboard's grid.
    pub fn rows(&self) -> [[u8; COLUMNS * 3]; ROWS] {
        let mut out = [[0; COLUMNS * 3]; ROWS];
        for (k, c) in keys().iter().zip(&self.0) {
            let Colour(r, g, b) = c.unwrap_or(Colour(0, 0, 0));
            out[k.row][k.column * 3..k.column * 3 + 3].copy_from_slice(&[r, g, b]);
        }
        out
    }

    /// How many colours it has.
    pub fn count(&self) -> usize {
        self.0.iter().flatten().collect::<BTreeSet<_>>().len()
    }

    /// For the settings file: the colour most keys have, then each other colour and its keys, with 000000 for dark.
    pub fn names(&self) -> (Colour, BTreeMap<Colour, Vec<String>>) {
        let most = self.most();
        let mut out: BTreeMap<Colour, Vec<String>> = BTreeMap::new();
        for (k, c) in keys().iter().zip(&self.0) {
            let c = c.unwrap_or(Colour(0, 0, 0));
            if c != most {
                out.entry(c).or_default().push(k.name.into());
            }
        }
        (most, out)
    }

    pub fn from_names(most: Colour, names: &BTreeMap<Colour, Vec<String>>) -> Result<Painting> {
        let mut out = Painting::default();
        out.set(&group("All keys"), Some(most));
        for (c, names) in names {
            for name in names {
                out.set(&find(name)?, Some(*c));
            }
        }
        Ok(out)
    }
}

/// The key with this name, or the keys of this group.
pub fn find(name: &str) -> Result<Vec<usize>> {
    if let Some(g) = GROUPS.iter().find(|g| g.eq_ignore_ascii_case(name)) {
        return Ok(group(g));
    }
    let i = keys().iter().position(|k| k.name.eq_ignore_ascii_case(name));
    i.map(|i| vec![i]).ok_or_else(|| Error::Invalid(format!("there's no key called \"{name}\"")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_has_its_own_name_and_place() {
        let mut names: Vec<_> = keys().iter().map(|k| k.name).collect();
        let mut places: Vec<_> = keys().iter().map(|k| (k.row, k.column)).collect();
        names.sort();
        names.dedup();
        places.sort();
        places.dedup();
        assert_eq!((keys().len(), names.len(), places.len()), (110, 110, 110));
        let sizes = GROUPS.map(|g| group(g).len());
        assert_eq!(sizes, [4, 4, 12, 17, 110]);
    }

    #[test]
    fn the_arrows_go_to_the_key_he_expects_and_reach_every_one() {
        let at = |name: &str| keys().iter().position(|k| k.name == name).unwrap();
        let go = |from: &str, (right, down)| keys()[beside(at(from), right, down)].name;
        let (left, right, up, down) = ((-1, 0), (1, 0), (0, -1), (0, 1));
        for (from, way, to) in [
            ("Esc", right, "F1"), ("Esc", down, "`"), ("Esc", left, "M6"), ("Esc", up, "Esc"), ("F12", right, "Print Screen"),
            ("A", right, "S"), ("S", up, "W"), ("S", down, "Z"), ("G", down, "V"), ("B", down, "Space"), ("Space", up, "B"),
            ("Enter", right, "Num 4"), ("Page Down", down, "Right"), ("End", down, "Up"), ("Up", down, "Down"), ("Up", left, "Right Shift"),
            ("Up", right, "Num 1"), ("Num 0", up, "Num 1"), ("Num -", down, "Num +"), ("Num +", down, "Num Enter"), ("Num Enter", up, "Num +"),
            ("Num 6", right, "Num +"), ("Num 3", right, "Num Enter"), ("Num .", right, "Num Enter"), ("Num +", left, "Num 9"),
            ("Num Enter", right, "Num Enter"), ("Tab", left, "M2"), ("M1", up, "M6"), ("Left Ctrl", down, "Left Ctrl"),
        ] {
            assert_eq!(go(from, way), to, "{from} {way:?}");
        }
        let (mut met, mut next) = (vec![at("Esc")], 0);
        while let Some(&k) = met.get(next) {
            next += 1;
            for (r, d) in [left, right, up, down] {
                let to = beside(k, r, d);
                if !met.contains(&to) {
                    met.push(to);
                }
            }
        }
        assert_eq!(met.len(), keys().len());
    }

    #[test]
    fn a_painting_survives_the_settings_file_and_lands_on_the_right_keys() {
        let (cyan, orange) = (Colour(0, 0xDC, 0xFF), Colour(0xFF, 0x7A, 0x1A));
        let mut p = Painting::all(cyan);
        p.set(&group("WASD"), Some(orange));
        p.set(&find("esc").unwrap(), None);
        assert_eq!({
            let (most, names) = p.names();
            assert_eq!((most, names.len(), names[&orange].len()), (cyan, 2, 4), "only what differs is written down");
            Painting::from_names(most, &names).unwrap()
        }, p);
        assert_eq!((p.most(), p.accent()), (cyan, Some(orange)));
        let rows = p.rows();
        assert_eq!(rows[2][3 * 3..3 * 4], [0xFF, 0x7A, 0x1A], "W is the fourth in its row");
        assert_eq!(rows[0][3..6], [0, 0, 0], "Esc is dark");
        assert_eq!(rows[5][21 * 3..], [0, 0, 0], "there's no key there");
    }
}
