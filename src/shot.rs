//! Headless screenshot mode for UI iteration.
//!
//! `RIFF_SHOT=/path/out.png` opens the window off-screen and unfocused (it is
//! never visible over the user's work), navigates to `RIFF_ROUTE`, waits
//! `RIFF_SHOT_DELAY` ms, captures its own window and quits. Capturing your own
//! window needs no screen-recording permission.
//!
//! RIFF_ROUTE: home | liked | search:<query> | playlist:<id> | album:<id> |
//! artist:<id> | lib:<n> (the n-th library item).

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use gpui::Window;
use objc::runtime::Object;
use objc::{msg_send, sel, sel_impl};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub struct ShotConfig {
    pub path: PathBuf,
    pub delay_ms: u64,
    pub route: Option<String>,
    pub width: f32,
    pub height: f32,
}

pub fn config() -> Option<ShotConfig> {
    let path = std::env::var_os("RIFF_SHOT")?;
    let num = |k: &str, d: f64| std::env::var(k).ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(d);
    Some(ShotConfig {
        path: path.into(),
        delay_ms: num("RIFF_SHOT_DELAY", 6000.) as u64,
        route: std::env::var("RIFF_ROUTE").ok(),
        width: num("RIFF_SHOT_W", 1400.) as f32,
        height: num("RIFF_SHOT_H", 900.) as f32,
    })
}

fn ns_window(window: &Window) -> Result<*mut Object> {
    let handle = HasWindowHandle::window_handle(window).map_err(|e| anyhow!("{e:?}"))?;
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return Err(anyhow!("not an AppKit window"));
    };
    let view = h.ns_view.as_ptr() as *mut Object;
    let win: *mut Object = unsafe { msg_send![view, window] };
    if win.is_null() {
        return Err(anyhow!("view has no window"));
    }
    Ok(win)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NSPoint {
    x: f64,
    y: f64,
}

/// Park the window far outside every display and show it without
/// activating the app, so it renders but nobody sees it.
pub fn park_offscreen(window: &Window) -> Result<()> {
    let win = ns_window(window)?;
    unsafe {
        let _: () = msg_send![win, setFrameOrigin: NSPoint { x: -20000.0, y: -20000.0 }];
        let _: () = msg_send![win, orderBack: std::ptr::null::<Object>()];
    }
    Ok(())
}

pub fn capture(window: &Window, path: &std::path::Path) -> Result<()> {
    use core_graphics::geometry::CGRect;
    use core_graphics::window::{
        create_image, kCGWindowImageBestResolution, kCGWindowImageBoundsIgnoreFraming,
        kCGWindowListOptionIncludingWindow,
    };
    let win = ns_window(window)?;
    let number: isize = unsafe { msg_send![win, windowNumber] };
    let rect = unsafe { core_graphics::display::CGRectNull };
    let _: &CGRect = &rect;
    let image = create_image(
        rect,
        kCGWindowListOptionIncludingWindow,
        number as u32,
        kCGWindowImageBoundsIgnoreFraming | kCGWindowImageBestResolution,
    )
    .context("CGWindowListCreateImage returned nothing")?;
    let (w, h, stride) = (image.width(), image.height(), image.bytes_per_row());
    let data = image.data();
    let bytes = data.bytes();
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = &bytes[y * stride..y * stride + w * 4];
        for px in row.chunks_exact(4) {
            // BGRA (premultiplied, opaque window) -> RGBA
            rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
        }
    }
    let img = image::RgbaImage::from_raw(w as u32, h as u32, rgba).context("bad image buffer")?;
    img.save(path)?;
    Ok(())
}
