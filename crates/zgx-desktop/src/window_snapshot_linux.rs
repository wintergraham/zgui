//! A window's snapshot on Linux under X11 (`Platform::window_snapshot`): the
//! window's client area as the user sees it, child windows (web pages,
//! video) included, which zgx's own frame doesn't hold.
//!
//! `GetImage` reads the window with its children. Under a compositing window
//! manager the window has storage of its own, whatever covers it on screen;
//! without one, what covers it is in the picture. A window that is
//! minimized, or a Wayland one, gives none.
use winit::{
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};
use x11rb::{
    connection::Connection as _,
    protocol::xproto::{ConnectionExt as _, ImageFormat, ImageOrder},
};
use zgx::{image::ImageData, platform::Pending};

/// The window's snapshot (see the module docs).
pub(crate) fn take(window: &Window) -> Pending<Option<ImageData>> {
    let image = capture(window);
    Box::pin(async move { image })
}

fn capture(window: &Window) -> Option<ImageData> {
    let id = match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok()?,
        RawWindowHandle::Xcb(handle) => handle.window.get(),
        _ => return None,
    };
    let (connection, _) = x11rb::connect(None).ok()?;
    let size = connection.get_geometry(id).ok()?.reply().ok()?;
    // An unviewable window is an error, which gives none.
    let shot = connection
        .get_image(ImageFormat::Z_PIXMAP, id, 0, 0, size.width, size.height, !0)
        .ok()?
        .reply()
        .ok()?;
    let (w, h) = (usize::from(size.width), usize::from(size.height));
    // 24 and 32 bits of depth are both four bytes a pixel, blue first on the
    // little-endian servers of every desktop.
    if connection.setup().image_byte_order != ImageOrder::LSB_FIRST || shot.data.len() != w * h * 4 {
        return None;
    }
    let rgba: Vec<u8> = shot
        .data
        .chunks_exact(4)
        .flat_map(|p| [p[2], p[1], p[0], 255])
        .collect();
    ImageData::new(w as u32, h as u32, rgba).ok()
}
