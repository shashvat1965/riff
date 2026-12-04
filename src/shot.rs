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

/// Kinds of synthetic mouse input for UI test scripts.
#[derive(Clone, Copy, Debug)]
pub enum MouseKind {
    Move,
    LeftDown,
    LeftUp,
    LeftDragged,
    RightDown,
    RightUp,
}

/// Native targets for synthetic input: gpui's view and its window, captured
/// while gpui is borrowed, used after it is released (gpui drops events that
/// arrive while its app state is borrowed).
#[derive(Clone, Copy)]
pub struct InputTarget {
    view: usize,
    window: usize,
}

pub fn input_target(window: &Window) -> Result<InputTarget> {
    let win = ns_window(window)?;
    let handle = HasWindowHandle::window_handle(window).map_err(|e| anyhow!("{e:?}"))?;
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return Err(anyhow!("not an AppKit window"));
    };
    Ok(InputTarget { view: h.ns_view.as_ptr() as usize, window: win as usize })
}

/// Deliver a native mouse event straight to gpui's view (not the window, so
/// AppKit never activates the app or touches the user's cursor). `x`/`y` are
/// window points from the top-left, like the screenshots (halved). Must be
/// called on the main thread, outside any gpui update.
pub fn send_mouse(t: InputTarget, kind: MouseKind, x: f64, y: f64, click_count: i64) -> Result<()> {
    let win = t.window as *mut Object;
    let gpui_view = t.view as *mut Object;
    unsafe {
        let view: *mut Object = msg_send![win, contentView];
        if view.is_null() {
            return Err(anyhow!("no content view"));
        }
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct NSRect {
            origin: NSPoint,
            size: NSPoint,
        }
        let frame: NSRect = msg_send![view, frame];
        let loc = NSPoint { x, y: frame.size.y - y };
        let number: isize = msg_send![win, windowNumber];
        // A synthetic right-mouse NSEvent carries no button number, so gpui
        // reads it as a left click. Send a control-click instead: AppKit and
        // gpui both treat ctrl+left as the secondary click.
        let (ns_type, flags): (u64, u64) = match kind {
            MouseKind::LeftDown => (1, 0),
            MouseKind::LeftUp => (2, 0),
            MouseKind::RightDown => (1, 1 << 18),
            MouseKind::RightUp => (2, 1 << 18),
            MouseKind::Move => (5, 0),
            MouseKind::LeftDragged => (6, 0),
        };
        let cls = objc::runtime::Class::get("NSEvent").ok_or_else(|| anyhow!("NSEvent missing"))?;
        let pinfo: *mut Object = msg_send![objc::runtime::Class::get("NSProcessInfo").unwrap(), processInfo];
        let uptime: f64 = msg_send![pinfo, systemUptime];
        let pressure: f32 = if matches!(kind, MouseKind::LeftDown | MouseKind::RightDown | MouseKind::LeftDragged) { 1.0 } else { 0.0 };
        let event: *mut Object = msg_send![cls,
            mouseEventWithType: ns_type
            location: loc
            modifierFlags: flags
            timestamp: uptime
            windowNumber: number
            context: std::ptr::null::<Object>()
            eventNumber: 0i64
            clickCount: click_count
            pressure: pressure];
        if event.is_null() {
            return Err(anyhow!("could not create NSEvent"));
        }
        let sel = match kind {
            MouseKind::LeftDown => objc::sel!(mouseDown:),
            MouseKind::LeftUp => objc::sel!(mouseUp:),
            MouseKind::RightDown => objc::sel!(mouseDown:),
            MouseKind::RightUp => objc::sel!(mouseUp:),
            MouseKind::Move => objc::sel!(mouseMoved:),
            MouseKind::LeftDragged => objc::sel!(mouseDragged:),
        };
        let _: () = objc::__send_message(gpui_view, sel, (event,)).map_err(|e| anyhow!("{e:?}"))?;
    }
    Ok(())
}

/// gpui keeps three full-window Metal drawables (~25 MB each on a large
/// Retina window). A music app never needs triple buffering: two halve that.
pub fn trim_drawables(window: &Window) -> Result<()> {
    let handle = HasWindowHandle::window_handle(window).map_err(|e| anyhow!("{e:?}"))?;
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return Err(anyhow!("not an AppKit window"));
    };
    let view = h.ns_view.as_ptr() as *mut Object;
    unsafe {
        let layer: *mut Object = msg_send![view, layer];
        if layer.is_null() {
            return Err(anyhow!("view has no layer"));
        }
        let sel = sel!(setMaximumDrawableCount:);
        let ok: bool = msg_send![layer, respondsToSelector: sel];
        if !ok {
            return Err(anyhow!("layer is not a CAMetalLayer"));
        }
        let _: () = msg_send![layer, setMaximumDrawableCount: 2usize];
    }
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NSSize {
    width: f64,
    height: f64,
}

unsafe impl objc::Encode for NSSize {
    fn encode() -> objc::Encoding {
        unsafe { objc::Encoding::from_str("{CGSize=dd}") }
    }
}

/// Miniplayer mode: float above other windows and allow a small window
/// (the normal window keeps its 960x600 minimum).
pub fn set_mini_window(window: &Window, mini: bool) -> Result<()> {
    let handle = HasWindowHandle::window_handle(window).map_err(|e| anyhow!("{e:?}"))?;
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return Err(anyhow!("not an AppKit window"));
    };
    let view = h.ns_view.as_ptr() as *mut Object;
    unsafe {
        let win: *mut Object = msg_send![view, window];
        if win.is_null() {
            return Err(anyhow!("view has no window"));
        }
        let min = if mini { NSSize { width: 280., height: 360. } } else { NSSize { width: 960., height: 600. } };
        let _: () = msg_send![win, setContentMinSize: min];
        // NSFloatingWindowLevel = 3, NSNormalWindowLevel = 0.
        let level: isize = if mini { 3 } else { 0 };
        let _: () = msg_send![win, setLevel: level];
    }
    Ok(())
}
