//! Right-click on a track row opens the shared menu (see `popup.rs`) with
//! Spotify's track items, at the click.

use gpui::{Context, InteractiveElement, MouseDownEvent, Pixels, Point, Styled, Window, px, rgb};

use crate::api::Track;
use crate::app::{Root, Tile};
use crate::ui::popup::{Popup, PopupKind};

#[derive(Clone)]
pub struct ContextMenu {
    pub track: Track,
    pub position: Point<Pixels>,
}

impl Root {
    pub fn open_menu(&mut self, track: Track, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = None;
        self.popup_sub = None;
        self.popup = Some(Popup { kind: PopupKind::Track(Box::new(track)), at: position });
        cx.notify();
    }

    /// Right-click on a card, library row or search result.
    pub fn open_item_menu(&mut self, tile: Tile, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = None;
        self.popup_sub = None;
        let kind = PopupKind::Item(Box::new(tile));
        self.prefetch_menu_state(&kind, cx);
        self.popup = Some(Popup { kind, at: position });
        cx.notify();
    }

    /// Close whichever overlay is open: the track menu or a popover.
    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        let track_menu = self.menu.take().is_some();
        let popup = self.popup.take().is_some();
        self.popup_sub = None;
        if track_menu || popup {
            cx.notify();
        }
    }

    /// Attach to a row: right-click opens the menu for `track`.
    pub fn menu_handler(
        track: Track,
        cx: &mut Context<Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static {
        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.open_menu(track.clone(), ev.position, cx);
        })
    }

    /// Attach to a card / library row: right-click opens its menu.
    pub fn item_menu_handler(
        tile: Tile,
        cx: &mut Context<Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static {
        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.open_item_menu(tile.clone(), ev.position, cx);
        })
    }

    pub fn render_menu(&mut self, _cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        None
    }
}

pub(super) trait EnabledStyle: Sized {
    fn when_enabled(self, enabled: bool) -> Self;
}

impl EnabledStyle for gpui::Stateful<gpui::Div> {
    fn when_enabled(self, enabled: bool) -> Self {
        if enabled {
            self.cursor_pointer().hover(|s| s.bg(rgb(0x2a2a2a)))
        } else {
            self.opacity(0.4)
        }
    }
}

#[allow(dead_code)]
fn _unused() -> Pixels {
    px(0.)
}
