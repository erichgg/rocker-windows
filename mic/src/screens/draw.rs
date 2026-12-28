//! The icon by the clock, drawn at exactly the size the taskbar wants, so it's never a shrunk blur. It's the mockup's
//! shape: a microphone, a line through it when it's muted, and a dot when something is listening.

use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};
use windows::core::Result;

use super::words::Face;

const WIDTH: f32 = 1.8;

fn to_line([x, y]: [f32; 2], [ax, ay]: [f32; 2], [bx, by]: [f32; 2]) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    ((x - ax - t * dx).powi(2) + (y - ay - t * dy).powi(2)).sqrt()
}

/// How far a point is from the middle of the drawn line, in a 24 by 24 box.
fn far(p: [f32; 2]) -> f32 {
    let body = (to_line(p, [12.0, 6.0], [12.0, 12.0]) - 3.0).abs();
    let (dx, dy) = (p[0] - 12.0, p[1] - 11.5);
    let arc = if dy >= 0.0 { ((dx * dx + dy * dy).sqrt() - 6.5).abs() } else { (((dx.abs() - 6.5).powi(2)) + dy * dy).sqrt() };
    body.min(arc).min(to_line(p, [12.0, 18.0], [12.0, 21.0]))
}

/// `size` by `size`, four bytes a pixel: blue, green, red, and how solid. The colour isn't multiplied by it.
pub fn pixels(face: Face, light: bool, size: usize) -> Vec<u8> {
    let [r, g, b] = match (face, light) {
        (Face::Live, false) => [0xFF, 0x7A, 0x5F],
        (Face::Live, true) => [0xC8, 0x35, 0x1A],
        (Face::On, false) => [0xAB, 0xAD, 0xB6],
        (Face::On, true) => [0x5F, 0x62, 0x6B],
        (Face::Muted, false) => [0xF3, 0xF1, 0xEE],
        (Face::Muted, true) => [0x17, 0x18, 0x1C],
    };
    // The drawing has 3 empty all round, and a small icon can't spare it.
    let unit = 20.0 / size as f32;
    let mut out = vec![0; size * size * 4];
    for (i, px) in out.chunks_exact_mut(4).enumerate() {
        let at = |v: usize| 2.0 + (v as f32 + 0.5) * unit;
        let p = [at(i % size), at(i / size)];
        // How much of the pixel is covered, from how far its middle is inside the edge.
        let cover = |inside: f32| (inside / unit + 0.5).clamp(0.0, 1.0);
        let half = WIDTH.max(1.15 * unit) / 2.0;
        let mut solid = cover(half - far(p));
        if face == Face::Muted {
            // A gap on the upper side of the line. Without it, at 16 pixels the two run together into a smudge.
            let above = (p[0] - p[1]) / std::f32::consts::SQRT_2;
            let gap = cover(above - half + unit).min(cover(half + 1.3 * unit - above));
            solid = (solid * (1.0 - gap)).max(cover(half - to_line(p, [4.0, 4.0], [20.0, 20.0])));
        }
        if face == Face::Live {
            let dot = ((p[0] - 18.6).powi(2) + (p[1] - 5.4).powi(2)).sqrt();
            // A gap round the dot, so it doesn't run into the microphone.
            solid = (solid * cover(dot - 4.6)).max(cover(3.4 - dot));
        }
        px.copy_from_slice(&[b, g, r, (solid * 255.0).round() as u8]);
    }
    out
}

/// Whoever asks for one owns it.
pub fn icon(face: Face, light: bool, size: i32) -> Result<HICON> {
    let drawn = pixels(face, light, size as usize);
    unsafe {
        let mut head = BITMAPINFO::default();
        head.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: size, biHeight: -size, biPlanes: 1, biBitCount: 32, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        let colour = CreateDIBSection(None, &head, DIB_RGB_COLORS, &mut bits, None, 0)?;
        std::ptr::copy_nonoverlapping(drawn.as_ptr(), bits as *mut u8, drawn.len());
        let mask = CreateBitmap(size, size, 1, 1, None);
        let icon = CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmColor: colour, hbmMask: mask, ..Default::default() });
        let _ = (DeleteObject(colour.into()), DeleteObject(mask.into()));
        icon
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_state_looks_different_at_every_size() {
        for size in [16, 20, 24, 32] {
            for light in [false, true] {
                let all = [Face::Live, Face::On, Face::Muted].map(|f| pixels(f, light, size));
                assert!(all.iter().all(|p| p.chunks_exact(4).any(|p| p[3] > 200) && p.chunks_exact(4).any(|p| p[3] == 0)));
                let shapes = all.map(|p| p.chunks_exact(4).map(|p| p[3]).collect::<Vec<_>>());
                assert!(shapes[0] != shapes[1] && shapes[1] != shapes[2], "by shape, not only by colour");
            }
        }
    }
}
