//! The window's size, its place, and its page from the last time, in `window.txt` in his folder. It isn't in `settings.json`,
//! because an older Rocker refuses a file with something in it that it doesn't know, and then going back a version would lose
//! his settings.

use std::path::Path;

const FILE: &str = "window.txt";

/// How the window was when it isn't full size, and whether it was. The size is for normal words and no scaling. The place is the
/// top left corner he can see, as Windows counts the screens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Last {
    pub size: [f32; 2],
    /// The picture Windows actually gave it, in pixels at that scaling. Older files only have the size he wanted.
    pub pixels: Option<[i32; 2]>,
    pub at: (i32, i32),
    pub full: bool,
    /// The room its screen had, and the scaling times the words. While those are the same, it goes back exactly.
    pub room: [i32; 4],
    pub scale: f32,
}

/// What's in the file. A part that's missing or damaged is None, and then that part is the way it always was. The page goes by
/// its name, because its number could mean another page once there's a new one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kept {
    pub place: Option<Last>,
    pub page: Option<String>,
}

impl Kept {
    pub fn read(home: &Path) -> Self {
        let text = std::fs::read_to_string(home.join(FILE)).unwrap_or_default();
        Self { place: Last::from(&text), page: value(&text, "page").map(Into::into) }
    }

    /// In one step, so a power cut leaves the old one or the new one.
    pub fn save(&self, home: &Path) -> std::io::Result<()> {
        let page = self.page.as_ref().map(|page| format!("page: {page}\n"));
        let new = home.join("window.new");
        std::fs::write(&new, self.place.map(|place| place.text()).unwrap_or_default() + &page.unwrap_or_default())?;
        std::fs::rename(&new, home.join(FILE))
    }
}

fn value<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines().find_map(|line| line.trim().strip_prefix(name)?.strip_prefix(": "))
}

impl Last {
    fn from(text: &str) -> Option<Self> {
        let value = |name| value(text, name);
        let near = |v: &i32| (-100_000..=100_000).contains(v);
        let size = numbers(value("size")?).filter(|size: &[f32; 2]| size.iter().all(|v| (200.0..=20000.0).contains(v)))?;
        let [x, y] = numbers(value("place")?).filter(|at: &[i32; 2]| at.iter().all(near))?;
        let room = numbers(value("screen")?).filter(|room: &[i32; 4]| room.iter().all(near) && room[0] < room[2] && room[1] < room[3])?;
        let [scale] = numbers(value("scale")?).filter(|[v]: &[f32; 1]| (0.5..=10.0).contains(v))?;
        let full = match value("full size")? {
            "on" => true,
            "off" => false,
            _ => return None,
        };
        let pixels = value("pixels").and_then(numbers).filter(|p: &[i32; 2]| p.iter().all(|v| (1..=100_000).contains(v)));
        Some(Self { size, pixels, at: (x, y), full, room, scale })
    }

    fn text(&self) -> String {
        let (Self { size: [w, h], at: (x, y), room: [left, top, right, bottom], scale, .. }, full) = (self, if self.full { "on" } else { "off" });
        let pixels = self.pixels.map(|[w, h]| format!("pixels: {w} {h}\n")).unwrap_or_default();
        format!("size: {w} {h}\nplace: {x} {y}\nfull size: {full}\nscreen: {left} {top} {right} {bottom}\nscale: {scale}\n{pixels}")
    }
}

fn numbers<T: std::str::FromStr, const N: usize>(text: &str) -> Option<[T; N]> {
    let all: Option<Vec<T>> = text.split(' ').map(|n| n.parse().ok()).collect();
    all?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_comes_back_as_it_was() {
        let home = std::env::temp_dir().join(format!("rocker-window-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        assert_eq!(Kept::read(&home), Kept::default());
        let usual = Last { size: [1416.0, 640.0], pixels: None, at: (67, 100), full: false, room: [0, 0, 1920, 1140], scale: 1.25 };
        for last in [usual, Last { size: [1226.4, 700.0 / 3.0], pixels: Some([1750, 640]), at: (-1913, -40), full: true, room: [-1920, -60, 0, 1020], scale: 1.25 * 1.15 }] {
            for kept in [Kept { place: Some(last), page: Some("running now".into()) }, Kept { place: None, page: Some("storage".into()) }, Kept { place: Some(last), page: None }] {
                kept.save(&home).unwrap();
                assert_eq!(Kept::read(&home), kept);
            }
        }
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn the_size_he_wanted_and_the_one_that_fitted_are_separate() {
        let old = "size: 1600 850\nplace: 0 0\nfull size: off\nscreen: 0 0 1920 1032\nscale: 1.2857143\n";
        let last = Last::from(old).unwrap();
        assert_eq!(last.pixels, None);
        let fitted = Last::from(&format!("{old}another line: 8\npixels: 1918 1031\n")).unwrap();
        assert_eq!(fitted, Last { pixels: Some([1918, 1031]), ..last });
        assert_eq!(Last::from(&fitted.text()), Some(fitted));
        for bad in ["", "0 0", "-1 1031", "1", "9999999999 500", "NaN 500", "1 2 3"] {
            assert_eq!(Last::from(&format!("{old}pixels: {bad}\n")), Some(last));
        }
    }

    #[test]
    fn a_damaged_file_counts_as_none() {
        let good = "size: 1416 640\nplace: 67 100\nfull size: off\nscreen: 0 0 1920 1140\nscale: 1.25\n";
        assert!(Last::from(good).is_some() && Last::from(&good.replace('\n', "\r\n")).is_some());
        for (was, now) in [("1416", "NaN"), ("1416", "inf"), ("640", "0"), ("640", "9999999"), ("640", ""), (" 640", ""), ("67", "99999999999"), ("67", "6.5"), ("off", "maybe"), ("place", "plac"), (" 1140", ""), ("1.25", "0"), ("1.25", "1.25 1")] {
            assert_eq!(Last::from(&good.replace(was, now)), None, "{was} as {now}");
        }
        for text in ["", "garbage", &good[..40], "\0\0\0\0"] {
            assert_eq!(Last::from(text), None, "{text}");
        }
    }
}
