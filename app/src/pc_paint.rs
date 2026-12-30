//! Draws This PC's pictures: the stack of apps, and the small lines. Column by column at the screen's real size, so one
//! costs a millisecond or two and only when its numbers change.

use desk_control::pc::view::Picture;
use rocker_theme::{Palette, Rgb};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// A gap wider than this many minutes is time the PC was off, so nothing is drawn across it.
const OFF: f32 = 5.0;

struct Canvas {
    w: usize,
    h: usize,
    px: SharedPixelBuffer<Rgba8Pixel>,
}

impl Canvas {
    fn new(w: usize, h: usize, back: Option<Rgb>) -> Canvas {
        let mut px = SharedPixelBuffer::new(w as u32, h as u32);
        let c = back.map_or(Rgba8Pixel { r: 0, g: 0, b: 0, a: 0 }, |Rgb(r, g, b)| Rgba8Pixel { r, g, b, a: 255 });
        px.make_mut_slice().fill(c);
        Canvas { w, h, px }
    }

    /// Mix a colour into one pixel. The colour is kept multiplied by how solid it is, which is what the renderer wants.
    fn mix(p: &mut Rgba8Pixel, Rgb(r, g, b): Rgb, much: f32) {
        let mix = |was: u8, now: u8| (was as f32 * (1.0 - much) + now as f32 * much).round() as u8;
        *p = Rgba8Pixel { r: mix(p.r, r), g: mix(p.g, g), b: mix(p.b, b), a: mix(p.a, 255) };
    }

    /// A stretch of one column, from `top` to `bottom`, with soft ends.
    fn column(&mut self, x: usize, top: f32, bottom: f32, colour: Rgb, much: f32) {
        let (top, bottom) = (top.clamp(0.0, self.h as f32), bottom.clamp(0.0, self.h as f32));
        if bottom <= top || x >= self.w {
            return;
        }
        let w = self.w;
        let px = self.px.make_mut_slice();
        for y in top as usize..(bottom.ceil() as usize).min(self.h) {
            let part = ((y + 1) as f32).min(bottom) - (y as f32).max(top);
            Canvas::mix(&mut px[y * w + x], colour, part * much);
        }
    }

    fn image(self) -> Image {
        Image::from_rgba8_premultiplied(self.px)
    }
}

/// The stacked picture on its own background. `bands` goes with `p.bands`, and is where each one's colour is in the theme's graph, and `chosen`
/// is the one with an edge.
/// `minutes` is how long the whole width is.
pub fn stack(p: &Picture, bands: &[usize], theme: &Palette, chosen: Option<usize>, minutes: f32, w: usize, h: usize, scale: f32) -> Image {
    let mut c = Canvas::new(w, h, Some(theme.mat));
    let colours = theme.graph();
    for tick in 1..4 {
        (0..scale.round().max(1.0) as usize).for_each(|i| c.column(w * tick / 4 + i, 0.0, h as f32, theme.ctl, 1.0));
    }
    // All there is, as a dashed line across the top.
    let dash = (4.0 * scale) as usize;
    (0..w).filter(|x| x / dash.max(1) % 2 == 0).for_each(|x| c.column(x, 0.0, scale, theme.off, 1.0));

    let tall = h as f32;
    let y = |v: f32| tall - (v / p.top).clamp(0.0, 1.0) * tall;
    let columns: Vec<Option<Vec<f32>>> = across(p, minutes, w).map(|one| one.map(|v| v.into_iter().map(&y).collect())).collect();
    let edge = 1.5 * scale;
    let thick = 2.0 * scale;
    for (x, edges) in columns.iter().enumerate() {
        let Some(edges) = edges else { continue };
        for (b, colour) in bands.iter().enumerate().take(edges.len() - 1) {
            let (bottom, top) = (edges[b], edges[b + 1]);
            c.column(x, top, bottom, colours[*colour], 1.0);
        }
        // A dark line between two bands, but never one that swallows a thin band whole.
        for b in 1..edges.len() {
            let room = (edges[b - 1] - edges[b]).min(edge);
            c.column(x, edges[b], edges[b] + room * 0.6, theme.mat, 1.0);
        }
    }
    if let Some(b) = chosen {
        // On a steep slope the same line covers more of a column.
        let slope = |x: usize, e: usize| {
            let at = |x: usize| columns.get(x).and_then(|c| c.as_ref()).map(|c| c[e]);
            let here = at(x)?;
            let (l, r) = (x.checked_sub(1).and_then(at).unwrap_or(here), at(x + 1).unwrap_or(here));
            Some((here, l.min(r).min(here), l.max(r).max(here), (r - l).abs() / 2.0))
        };
        for x in 0..w {
            for e in [b, b + 1] {
                let Some((here, low, high, steep)) = slope(x, e) else { continue };
                let half = thick / 2.0 * (1.0 + steep * steep).sqrt();
                c.column(x, (here - half).max(low - thick), (here + half).min(high + thick), theme.ink, 1.0);
            }
            let ends = |x: Option<usize>| x.and_then(|x| columns.get(x)).is_none_or(|c| c.is_none());
            if let Some(e) = &columns[x] {
                let near = (1..=thick as usize).any(|d| ends(x.checked_sub(d)) || ends(Some(x + d)));
                if near && e[b] - e[b + 1] > 0.5 {
                    c.column(x, e[b + 1], e[b], theme.ink, 1.0);
                }
            }
        }
    }
    c.image()
}

/// For each column, where every band starts and ends, in the picture's own unit. None where nothing was written down.
fn across(p: &Picture, minutes: f32, w: usize) -> impl Iterator<Item = Option<Vec<f32>>> + '_ {
    let off = OFF / minutes.max(1.0);
    let sums = |v: &[f32]| {
        let mut sum = 0.0;
        std::iter::once(0.0).chain(v.iter().map(move |n| { sum += n; sum })).collect::<Vec<f32>>()
    };
    let mut next = 0;
    (0..w).map(move |x| {
        let at = x as f32 / (w - 1).max(1) as f32;
        while next < p.moments.len() && p.moments[next].0 < at {
            next += 1;
        }
        let after = p.moments.get(next)?;
        let Some(before) = next.checked_sub(1).map(|i| &p.moments[i]) else {
            return (after.0 - at < 0.001).then(|| sums(&after.1));
        };
        let gap = after.0 - before.0;
        if gap > off {
            return None;
        }
        let part = if gap > 0.0 { (at - before.0) / gap } else { 1.0 };
        let mixed: Vec<f32> = before.1.iter().zip(&after.1).map(|(a, b)| a + (b - a) * part).collect();
        Some(sums(&mixed))
    })
}

/// Which band is at a place in the picture, and the moment nearest to it. Both places go from 0 to 1, from the top left.
pub fn at(p: &Picture, minutes: f32, x: f32, y: f32) -> (Option<usize>, Option<usize>) {
    let w = 2000;
    let column = across(p, minutes, w).nth(((x.clamp(0.0, 1.0)) * (w - 1) as f32) as usize).flatten();
    let value = (1.0 - y) * p.top;
    let band = column.and_then(|c| c.windows(2).position(|e| value >= e[0] && value < e[1]));
    let off = OFF / minutes.max(1.0);
    let near = p.moments.iter().enumerate().min_by(|a, b| (a.1.0 - x).abs().total_cmp(&(b.1.0 - x).abs()));
    (band, near.filter(|m| (m.1.0 - x).abs() <= off).map(|m| m.0))
}

/// Where a band's middle is at the right-hand end, from 0 at the top to 1, for its label.
pub fn middles(p: &Picture) -> Vec<f32> {
    let Some(last) = p.moments.last() else { return vec![1.0; p.bands.len()] };
    let mut sum = 0.0;
    let middle = |v: &f32| {
        sum += v;
        1.0 - ((sum - v / 2.0) / p.top).clamp(0.0, 1.0)
    };
    last.1.iter().map(middle).collect()
}

/// A line with nothing behind it, or with a pale fill under it. Points go from 0 to 1 both ways.
pub fn line(points: &[(f32, f32)], colour: Rgb, thick: f32, fill: bool, w: usize, h: usize) -> Image {
    filled(points, colour, thick, if fill { 0.16 } else { 0.0 }, w, h)
}

/// The same, with as strong a fill as it's given: 0 for none, and 1 for solid.
pub fn filled(points: &[(f32, f32)], colour: Rgb, thick: f32, fill: f32, w: usize, h: usize) -> Image {
    drawn(points, colour, thick, fill, w, h).image()
}

fn drawn(points: &[(f32, f32)], colour: Rgb, thick: f32, fill: f32, w: usize, h: usize) -> Canvas {
    let mut c = Canvas::new(w, h, None);
    if points.is_empty() {
        return c;
    }
    let room = h as f32 - thick - 1.0;
    let y = |v: f32| h as f32 - thick / 2.0 - 0.5 - v.clamp(0.0, 1.0) * room;
    // Many minutes can share one column, and then it's their average.
    let mut columns: Vec<Option<f32>> = vec![None; w];
    let (mut sum, mut many, mut in_column) = (0.0, 0, usize::MAX);
    for (x, v) in points {
        let to = ((x.clamp(0.0, 1.0) * (w - 1) as f32).round() as usize).min(w - 1);
        if to != in_column {
            (sum, many, in_column) = (0.0, 0, to);
        }
        sum += v;
        many += 1;
        columns[to] = Some(y(sum / many as f32));
    }
    let known: Vec<(usize, f32)> = columns.iter().enumerate().filter_map(|(x, v)| Some((x, (*v)?))).collect();
    for pair in known.windows(2) {
        let ((a, from), (b, to)) = (pair[0], pair[1]);
        (a..b).for_each(|x| columns[x] = Some(from + (to - from) * (x - a) as f32 / (b - a) as f32));
    }
    for x in 0..w {
        let Some(here) = columns[x] else { continue };
        let side = |x: Option<usize>| x.and_then(|x| *columns.get(x)?).unwrap_or(here);
        let (l, r) = (side(x.checked_sub(1)), side(Some(x + 1)));
        if fill > 0.0 {
            c.column(x, here, h as f32, colour, fill);
        }
        // Halfway to each neighbour, so a jump is still joined up.
        let (low, high) = (here.min((here + l) / 2.0).min((here + r) / 2.0), here.max((here + l) / 2.0).max((here + r) / 2.0));
        c.column(x, low - thick / 2.0, high + thick / 2.0, colour, 1.0);
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use desk_control::pc::view::Band;

    fn picture(moments: Vec<(f32, Vec<f32>)>) -> Picture {
        let band = |n: &str| Band { app: Some(n.into()), name: n.into(), kind: None, now: String::new() };
        Picture { bands: vec![band("a"), band("b")], moments, top: 100.0, note: String::new() }
    }

    fn pixel(i: &Image, x: u32, y: u32) -> Rgb {
        let b = i.to_rgba8_premultiplied().unwrap();
        let p = b.as_slice()[(y * b.width() + x) as usize];
        Rgb(p.r, p.g, p.b)
    }

    #[test]
    fn a_band_is_as_tall_as_its_share() {
        let p = picture(vec![(0.0, vec![50.0, 25.0]), (1.0, vec![50.0, 25.0])]);
        let theme = rocker_theme::now().colours;
        let (a, b) = (theme.graph()[0], theme.graph()[1]);
        let i = stack(&p, &[0, 1], &theme, None, 1.0, 101, 200, 1.0);
        assert_eq!((pixel(&i, 10, 190), pixel(&i, 10, 105), pixel(&i, 10, 80)), (a, a, b));
        assert_eq!(pixel(&i, 10, 40), theme.mat);
        assert_eq!(middles(&p), [0.75, 0.375]);
        assert_eq!(at(&p, 1.0, 0.5, 0.9), (Some(0), Some(0)));
        assert_eq!(at(&p, 1.0, 0.9, 0.4), (Some(1), Some(1)));
        assert_eq!(at(&p, 1.0, 0.9, 0.1).0, None);
    }

    #[test]
    fn nothing_is_drawn_for_the_time_the_pc_was_off() {
        let p = picture(vec![(0.0, vec![50.0, 0.0]), (0.1, vec![50.0, 0.0]), (0.9, vec![50.0, 0.0]), (1.0, vec![50.0, 0.0])]);
        // Ten minutes across in all, so two of the points are eight minutes apart.
        let theme = rocker_theme::now().colours;
        let i = stack(&p, &[0, 1], &theme, None, 10.0, 101, 100, 1.0);
        assert_eq!((pixel(&i, 5, 90), pixel(&i, 45, 90), pixel(&i, 95, 90)), (theme.graph()[0], theme.mat, theme.graph()[0]));
        assert_eq!(at(&p, 10.0, 0.4, 0.9).0, None);
    }
}
