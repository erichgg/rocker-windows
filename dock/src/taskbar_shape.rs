//! Save rectangles, never handles or pointers. A bare number is a marker
//! from a previous version, or a bar with no window region.
use super::*;

type Shape = Vec<[i32; 4]>;

fn read(win: HWND) -> Result<Option<Shape>, ()> {
    unsafe {
        let r = CreateRectRgn(0, 0, 0, 0);
        if r.is_invalid() {
            return Err(());
        }
        let kind = GetWindowRgn(win, r);
        if kind.0 == 0 {
            let _ = DeleteObject(r.into());
            return Ok(None);
        }
        let size = GetRegionData(r, 0, None);
        if !(32..=1_048_576).contains(&size) {
            let _ = DeleteObject(r.into());
            return Err(());
        }
        // RGNDATAHEADER is eight 32-bit words followed by RECTs.
        let mut data = vec![0i32; (size as usize).div_ceil(4)];
        let got = GetRegionData(r, size, Some(data.as_mut_ptr().cast()));
        let _ = DeleteObject(r.into());
        if got != size
            || data[0] != 32
            || data[1] != 1
            || data[2] < 0
            || data[2] as usize * 4 + 8 != data.len()
        {
            return Err(());
        }
        Ok(Some(
            data[8..]
                .chunks_exact(4)
                .map(|v| [v[0], v[1], v[2], v[3]])
                .collect(),
        ))
    }
}

fn size(win: HWND) -> Option<(i32, i32)> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(win, &mut rect) }.ok()?;
    let width = rect.right.checked_sub(rect.left)?;
    let height = rect.bottom.checked_sub(rect.top)?;
    (width > 0 && height > 0).then_some((width, height))
}

pub(super) fn capture(win: HWND, bits: usize) -> Option<String> {
    match read(win).ok()? {
        // An empty region may be another owner's clip. Don't take it.
        Some(r) if r.is_empty() => None,
        Some(r) => Some(format!("{bits}\n{}", serde_json::to_string(&(size(win)?, r)).ok()?)),
        None => Some(bits.to_string()),
    }
}

pub(super) fn put(win: HWND, text: &str) -> bool {
    let target = match text.lines().nth(1) {
        // A region from an older marker has no dimensions. Clearing
        // it is safer than applying a clip from a different display.
        Some(line) => match serde_json::from_str::<((i32, i32), Shape)>(line) {
            Ok((saved, r)) if Some(saved) == size(win) && !r.is_empty() && r.len() <= 65536
                && r.iter().all(|&[l,t,x,y]| l < x && t < y)
                && r.iter().any(|&[l,t,x,y]| l < saved.0 && t < saved.1 && x > 0 && y > 0) => Some(r),
            _ => return false,
        },
        None => None,
    };
    if read(win).as_ref() == Ok(&target) {
        return true;
    }
    unsafe {
        let region = if let Some(parts) = &target {
            let r = CreateRectRgn(0, 0, 0, 0);
            if r.is_invalid() {
                return false;
            }
            for &[l, t, x, y] in parts {
                let part = CreateRectRgn(l, t, x, y);
                let ok =
                    !part.is_invalid() && CombineRgn(Some(r), Some(r), Some(part), RGN_OR).0 != 0;
                if !part.is_invalid() {
                    let _ = DeleteObject(part.into());
                }
                if !ok {
                    let _ = DeleteObject(r.into());
                    return false;
                }
            }
            Some(r)
        } else {
            None
        };
        if SetWindowRgn(win, region, true) == 0 {
            if let Some(r) = region {
                let _ = DeleteObject(r.into());
            }
            return false;
        }
    }
    read(win) == Ok(target)
}

// Window shape is optional. Neither a damaged marker, a resize nor
// Explorer changing the shape during ShowWindow may veto the return.
pub(super) fn restore(win: HWND, text: &str) {
    if !put(win, text) {
        unsafe { let _ = SetWindowRgn(win, None, true); }
    }
}
