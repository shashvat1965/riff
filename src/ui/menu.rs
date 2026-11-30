//! Right-click context menu for track rows (Spotify styling), drawn as a
//! deferred + anchored overlay so it floats above everything else.

use gpui::{
    ClipboardItem, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Pixels, Point, SharedString, StatefulInteractiveElement, Styled, Window,
    anchored, deferred, div, px, rgb,
};

use crate::api::Track;
use crate::app::{Root, Route};
use crate::theme;

#[derive(Clone)]
pub struct ContextMenu {
    pub track: Track,
    pub position: Point<Pixels>,
}

impl Root {
    pub fn open_menu(&mut self, track: Track, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.popup = None;
        self.menu = Some(ContextMenu { track, position });
        cx.notify();
    }

    /// Close whichever overlay is open: the track menu or a popover.
    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        let track_menu = self.menu.take().is_some();
        let popup = self.popup.take().is_some();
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

    pub fn render_menu(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let menu = self.menu.clone()?;
        let track = menu.track;
        let liked = self.is_liked(&track);

        let item = |id: &'static str, label: &str, enabled: bool| {
            div()
                .id(id)
                .h(px(40.))
                .px_3()
                .flex()
                .items_center()
                .rounded(px(2.))
                .text_size(px(14.))
                .when_enabled(enabled)
                .child(SharedString::from(label.to_string()))
        };

        let t = track.clone();
        let add = item("cm-queue", "Add to queue", true).on_click(cx.listener(move |this, _, _, cx| {
            this.close_menu(cx);
            this.add_to_queue(t.clone(), cx);
        }));

        let artist = track.artists.first().and_then(|a| a.id.clone());
        let go_artist = item("cm-artist", "Go to artist", artist.is_some()).on_click(cx.listener(
            move |this, _, window, cx| {
                this.close_menu(cx);
                if let Some(id) = artist.clone() {
                    this.navigate(Route::Artist(id), window, cx);
                }
            },
        ));

        let album = track.album.as_ref().and_then(|a| a.id.clone());
        let go_album = item("cm-album", "Go to album", album.is_some()).on_click(cx.listener(
            move |this, _, window, cx| {
                this.close_menu(cx);
                if let Some(id) = album.clone() {
                    this.navigate(Route::Album(id), window, cx);
                }
            },
        ));

        let id = track.id.clone();
        let like = item(
            "cm-like",
            if liked { "Remove from your Liked Songs" } else { "Save to your Liked Songs" },
            id.is_some(),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.close_menu(cx);
            if let Some(id) = id.clone() {
                this.toggle_like(id, cx);
            }
        }));

        let id = track.id.clone();
        let copy = item("cm-copy", "Copy song link", id.is_some()).on_click(cx.listener(
            move |this, _, _, cx| {
                this.close_menu(cx);
                if let Some(id) = id.clone() {
                    cx.write_to_clipboard(ClipboardItem::new_string(format!(
                        "https://open.spotify.com/track/{id}"
                    )));
                }
            },
        ));

        let panel = div()
            .id("context-menu")
            .occlude()
            .w(px(260.))
            .p_1()
            .rounded(px(4.))
            .bg(rgb(0x282828))
            .text_color(theme::text())
            .shadow_lg()
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_menu(cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(add)
            .child(go_artist)
            .child(go_album)
            .child(like)
            .child(copy);

        Some(
            deferred(
                anchored().position(menu.position).snap_to_window_with_margin(px(8.)).child(panel),
            )
            .with_priority(10)
            .into_any_element(),
        )
    }
}

pub(super) trait EnabledStyle: Sized {
    fn when_enabled(self, enabled: bool) -> Self;
}

impl EnabledStyle for gpui::Stateful<gpui::Div> {
    fn when_enabled(self, enabled: bool) -> Self {
        if enabled {
            self.cursor_pointer().hover(|s| s.bg(rgb(0x3e3e3e)))
        } else {
            self.opacity(0.4)
        }
    }
}
