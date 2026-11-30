//! Colors and sizes matching the Spotify desktop client's dark theme.

use gpui::{Hsla, Rgba, rgb, rgba};

pub fn base() -> Rgba {
    rgb(0x000000)
}
pub fn surface() -> Rgba {
    rgb(0x121212)
}
pub fn elevated() -> Rgba {
    rgb(0x1f1f1f)
}
pub fn highlight() -> Rgba {
    rgb(0x2a2a2a)
}
pub fn press() -> Rgba {
    rgb(0x333333)
}
pub fn text() -> Rgba {
    rgb(0xffffff)
}
pub fn subdued() -> Rgba {
    rgb(0xb3b3b3)
}
pub fn dim() -> Rgba {
    rgb(0x727272)
}
pub fn green() -> Rgba {
    rgb(0x1ed760)
}
pub fn green_hover() -> Rgba {
    rgb(0x3be477)
}
pub fn card_hover() -> Rgba {
    rgba(0xffffff12)
}
pub fn row_hover() -> Rgba {
    rgba(0xffffff1a)
}
pub fn tile() -> Rgba {
    rgba(0xffffff1a)
}
pub fn tile_hover() -> Rgba {
    rgba(0xffffff33)
}
pub fn divider() -> Rgba {
    rgba(0xffffff1a)
}

/// Liked Songs gradient endpoints.
pub fn liked_from() -> Hsla {
    rgb(0x450af5).into()
}
pub fn liked_to() -> Hsla {
    rgb(0xc4efd9).into()
}

pub const FONT: &str = ".SystemUIFont";
