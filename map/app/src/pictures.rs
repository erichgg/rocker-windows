//! Pictures read through Windows' own decoder, cut or fitted to the size asked for.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::Win32::Foundation::{GENERIC_READ, SIZE};
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_THUMBNAILONLY};
use windows::core::{PCWSTR, Result};

pub fn is(end: &str) -> bool { matches!(end, "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "avif") }

/// Once on each thread that reads pictures.
pub fn begin() {
    // SAFETY: this thread's own setting. It lasts until the thread ends.
    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
}

pub fn wide(p: &Path) -> Vec<u16> { p.as_os_str().encode_wide().chain([0]).collect() }

/// The picture at this size, as colours and see-through. Cut to fill, from the top of a tall one, or `whole` with clear edges.
pub fn small(p: &Path, w: u32, h: u32, whole: bool) -> Option<Vec<u8>> {
    let (px, w2, h2) = read(p, |iw, ih| {
        let (a, b) = (w as f64 / iw as f64, h as f64 / ih as f64);
        if whole { a.min(b) } else { a.max(b) }
    }).ok()?;
    let mut out = vec![0; (w * h * 4) as usize];
    let (dx, dy) = ((w as i32 - w2 as i32) / 2, if whole { (h as i32 - h2 as i32) / 2 } else { ((h as i32 - h2 as i32) / 2).max(-(h as i32) / 8).min(0) });
    for y in 0..h as i32 { for x in 0..w as i32 {
        let (sx, sy) = (x - dx, y - dy);
        if sx < 0 || sy < 0 || sx >= w2 as i32 || sy >= h2 as i32 { continue }
        let (a, b) = (((y * w as i32 + x) * 4) as usize, ((sy * w2 as i32 + sx) * 4) as usize);
        out[a..a + 4].copy_from_slice(&px[b..b + 4]);
    } }
    Some(out)
}

/// A logo's main colour, as a hue, read once. None for a grey one. Blue is moved aside, since blue means working.
pub fn hue(p: &str) -> Option<f32> {
    use std::{collections::HashMap, sync::Mutex};
    static KNOWN: Mutex<Option<HashMap<String, Option<f32>>>> = Mutex::new(None);
    if let Some(h) = KNOWN.lock().unwrap().get_or_insert_default().get(p) { return *h }
    begin();
    let found = p.lines().find_map(|p| small(Path::new(p), 32, 32, true)).and_then(|px| {
        // Each pixel votes for its hue, by how strong its colour is.
        let mut votes = [0f32; 36];
        for c in px.chunks_exact(4).filter(|c| c[3] > 128) {
            let l = |v: u8| { let v = v as f32 / 255.; if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
            let (r, g, b) = (l(c[0]), l(c[1]), l(c[2]));
            let (l, m, s) = ((0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt(), (0.211_903_5 * r + 0.680_699_55 * g + 0.107_396_96 * b).cbrt(), (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt());
            let (a, b) = (1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s, 0.025_904_04 * l + 0.782_771_77 * m - 0.808_675_77 * s);
            let c = a.hypot(b);
            if c > 0.06 { votes[(b.atan2(a).to_degrees().rem_euclid(360.) / 10.) as usize % 36] += c }
        }
        let (n, v) = votes.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
        (*v > 1.).then(|| match n as f32 * 10. + 5. { h @ 225f32..245. => h - 25., h @ 245f32..285. => h + 40., h => h })
    });
    KNOWN.lock().unwrap().get_or_insert_default().insert(p.into(), found);
    found
}

/// The whole picture, no bigger than this, for a closer look.
pub fn large(p: &Path, w: u32, h: u32) -> Option<(Vec<u8>, u32, u32)> { read(p, |iw, ih| (w as f64 / iw as f64).min(h as f64 / ih as f64).min(1.)).ok() }

fn read(p: &Path, scale: impl Fn(u32, u32) -> f64) -> Result<(Vec<u8>, u32, u32)> {
    if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("webp")) { if let Some(v) = webp(p, &scale) { return Ok(v) } }
    let name = wide(p);
    // SAFETY: COM calls on this thread's own objects, and a buffer of the size they're told.
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let d = f.CreateDecoderFromFilename(PCWSTR(name.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = d.GetFrame(0)?;
        let (mut iw, mut ih) = (0, 0);
        frame.GetSize(&mut iw, &mut ih)?;
        let k = scale(iw.max(1), ih.max(1));
        let (w, h) = (((iw as f64 * k).ceil() as u32).max(1), ((ih as f64 * k).ceil() as u32).max(1));
        let s = f.CreateBitmapScaler()?;
        s.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
        let c = f.CreateFormatConverter()?;
        c.Initialize(&s, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0., WICBitmapPaletteTypeCustom)?;
        let mut px = vec![0; w as usize * h as usize * 4];
        c.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
        Ok((px, w, h))
    }
}

fn webp(p: &Path, scale: impl Fn(u32, u32) -> f64) -> Option<(Vec<u8>, u32, u32)> {
    let mut d = image_webp::WebPDecoder::new(std::io::BufReader::new(std::fs::File::open(p).ok()?)).ok()?;
    let ((iw, ih), n) = (d.dimensions(), if d.has_alpha() { 4 } else { 3 });
    if iw as u64 * ih as u64 > 60_000_000 { return None }
    let mut px = vec![0; d.output_buffer_size()?];
    d.read_image(&mut px).ok()?;
    let k = scale(iw, ih);
    let (w, h) = (((iw as f64 * k).ceil() as u32).max(1), ((ih as f64 * k).ceil() as u32).max(1));
    let mut out = Vec::with_capacity(w as usize * h as usize * 4);
    // Each new pixel is the average of the ones it covers, weighed by how solid they are.
    let span = |i: u32, new: u32, old: u32| { let a = i as u64 * old as u64 / new as u64; (a as u32, (((i as u64 + 1) * old as u64).div_ceil(new as u64) as u32).clamp(a as u32 + 1, old)) };
    for y in 0..h { let (y0, y1) = span(y, h, ih); for x in 0..w {
        let (x0, x1) = span(x, w, iw);
        let (mut sum, mut solid) = ([0u64; 3], 0u64);
        for yy in y0..y1 { for xx in x0..x1 {
            let i = (yy as usize * iw as usize + xx as usize) * n;
            let a = if n == 4 { px[i + 3] as u64 } else { 255 };
            for c in 0..3 { sum[c] += px[i + c] as u64 * a }
            solid += a;
        } }
        out.extend(sum.map(|s| (s / solid.max(1)) as u8));
        out.push((solid / ((y1 - y0) as u64 * (x1 - x0) as u64)) as u8);
    } }
    Some((out, w, h))
}

/// What Windows shows for a PDF, a Word file, or a film.
pub fn windows(p: &Path, w: u32, h: u32) -> Option<Vec<u8>> {
    let name = wide(p);
    // SAFETY: the bitmap Windows makes is read into a buffer of its own size, and then let go.
    let (px, bw, bh) = unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None).ok()?;
        let b = item.GetImage(SIZE { cx: w as i32, cy: w as i32 }, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let mut o = BITMAP::default();
        GetObjectW(b.into(), size_of::<BITMAP>() as i32, Some(&mut o as *mut _ as *mut _));
        let mut info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: o.bmWidth, biHeight: -o.bmHeight, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
        let mut px = vec![0u8; (o.bmWidth * o.bmHeight * 4) as usize];
        let dc = GetDC(None);
        let got = GetDIBits(dc, b, 0, o.bmHeight as u32, Some(px.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(b.into());
        if got == 0 { return None }
        (px, o.bmWidth, o.bmHeight)
    };
    let k = (bw as f32 / w as f32).min(bh as f32 / h as f32);
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h { for x in 0..w {
        let (sx, sy) = (((x as f32 * k + (bw as f32 - w as f32 * k) / 2.) as i32).clamp(0, bw - 1), ((y as f32 * k) as i32).clamp(0, bh - 1));
        let i = ((sy * bw + sx) * 4) as usize;
        out.extend([px[i + 2], px[i + 1], px[i], 255]);
    } }
    Some(out)
}

/// How big a picture is, without reading the rest of it.
pub fn size(p: &Path) -> Option<(u32, u32)> {
    if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("webp")) { return Some(image_webp::WebPDecoder::new(std::io::BufReader::new(std::fs::File::open(p).ok()?)).ok()?.dimensions()) }
    let name = wide(p);
    // SAFETY: COM calls on this thread's own objects.
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let d = f.CreateDecoderFromFilename(PCWSTR(name.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        let (mut w, mut h) = (0, 0);
        d.GetFrame(0).ok()?.GetSize(&mut w, &mut h).ok()?;
        (w > 0 && h > 0).then_some((w, h))
    }
}
