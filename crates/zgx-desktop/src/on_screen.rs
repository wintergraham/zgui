//! Whether what a window presented is what the screen shows: Windows' answer
//! where the compositor's own statistics say nothing
//! (`GpuRenderer::presents_never_shown`).

/// Points compared at least, and the least their brightness must vary (its
/// standard deviation, of 255): a plain frame looks like any background.
const LEAST_POINTS: usize = 200;
const LEAST_CONTRAST: f64 = 4.;
/// How alike the two are when the window shows (Pearson's correlation).
const ALIKE: f64 = 0.7;

/// Whether `points`, each the brightness presented and the one on screen
/// there, show the same picture: by how they vary together, so a display's
/// own colours don't count. None when too few or too plain to tell.
fn same_picture(points: &[(f64, f64)]) -> Option<bool> {
    let count = points.len() as f64;
    if points.len() < LEAST_POINTS {
        return None;
    }
    let mean = |of: fn(&(f64, f64)) -> f64| points.iter().map(of).sum::<f64>() / count;
    let (presented, screen) = (mean(|p| p.0), mean(|p| p.1));
    let (mut both, mut own, mut other) = (0., 0., 0.);
    for (a, b) in points {
        let (a, b) = (a - presented, b - screen);
        both += a * b;
        own += a * a;
        other += b * b;
    }
    if (own / count).sqrt() < LEAST_CONTRAST {
        return None;
    }
    Some(other > 0. && both / (own * other).sqrt() >= ALIKE)
}

/// Whether the screen shows `window` as `renderer` last presented it, in its
/// top rows, where nothing covers it and it is opaque. None when that can't
/// be told.
#[cfg(windows)]
pub(crate) fn shows(
    window: &winit::window::Window,
    renderer: &zgx_gpu::GpuRenderer,
) -> Option<bool> {
    use windows::Win32::{
        Foundation::{HWND, POINT},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC, SRCCOPY, SelectObject,
        },
        UI::WindowsAndMessaging::WindowFromPoint,
    };
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    /// Rows looked at, and the pixels between two points.
    const ROWS: u32 = 400;
    const EVERY: usize = 4;
    let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    let hwnd = HWND(handle.hwnd.get() as *mut _);
    let size = window.inner_size();
    let at = window.inner_position().ok()?;
    let (width, height) = (size.width, size.height.min(ROWS));
    let presented = renderer.readback().ok()?;
    if width == 0 || height == 0 || presented.len() != (size.width * size.height * 4) as usize {
        return None;
    }
    let mut screen = vec![0u8; (width * height * 4) as usize];
    // SAFETY: GDI objects made here and freed below; the section's bits are
    // `width` by `height` BGRA pixels, read before it goes.
    unsafe {
        let from = GetDC(None);
        let to = CreateCompatibleDC(Some(from));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let section = CreateDIBSection(Some(from), &info, DIB_RGB_COLORS, &mut bits, None, 0);
        let copied = section.is_ok_and(|section| {
            let before = SelectObject(to, section.into());
            let copied = BitBlt(
                to,
                0,
                0,
                width as i32,
                height as i32,
                Some(from),
                at.x,
                at.y,
                SRCCOPY,
            )
            .is_ok();
            if copied && !bits.is_null() {
                std::ptr::copy_nonoverlapping(bits.cast(), screen.as_mut_ptr(), screen.len());
            }
            SelectObject(to, before);
            let _ = DeleteObject(section.into());
            copied && !bits.is_null()
        });
        let _ = DeleteDC(to);
        ReleaseDC(None, from);
        if !copied {
            return None;
        }
    }
    let mut points = Vec::new();
    for y in (0..height as usize).step_by(EVERY) {
        for x in (0..width as usize).step_by(EVERY) {
            let i = (y * width as usize + x) * 4;
            let (own, there) = (&presented[i..i + 4], &screen[i..i + 4]);
            if own[3] != 255 {
                continue;
            }
            let point = POINT {
                x: at.x + x as i32,
                y: at.y + y as i32,
            };
            // SAFETY: Asks which window is there; its own, not a child's.
            if unsafe { WindowFromPoint(point) } != hwnd {
                continue;
            }
            let sum = |pixel: &[u8]| pixel[..3].iter().map(|&c| f64::from(c)).sum::<f64>() / 3.;
            points.push((sum(own), sum(there)));
        }
    }
    same_picture(&points)
}

#[cfg(test)]
mod tests {
    use super::same_picture;

    /// Text's brightness on a dark window: mostly the background.
    fn text() -> impl Iterator<Item = f64> {
        (0..1000).map(|i| if i % 9 == 0 { 220. } else { 30. })
    }

    #[test]
    fn a_window_shows_when_the_screen_varies_as_its_frame_does() {
        let on = |screen: fn(usize, f64) -> f64| -> Vec<_> {
            (text().enumerate())
                .map(|(i, own)| (own, screen(i, own)))
                .collect()
        };
        assert_eq!(same_picture(&on(|_, own| own)), Some(true));
        // A display's own colours.
        assert_eq!(same_picture(&on(|_, own| 40. + own * 0.6)), Some(true));
        // Its background alone, or what is behind it.
        assert_eq!(same_picture(&on(|_, _| 30.)), Some(false));
        let behind = on(|i, _| ((i * 7919) % 251) as f64);
        assert_eq!(same_picture(&behind), Some(false));
    }

    #[test]
    fn a_plain_frame_says_nothing() {
        assert_eq!(same_picture(&vec![(30., 30.); 1000]), None);
        assert_eq!(same_picture(&[(0., 0.), (255., 255.)]), None);
    }
}
