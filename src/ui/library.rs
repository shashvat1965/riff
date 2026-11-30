//! "Your Library" sidebar.

use gpui::{
    Context, FontWeight, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, div, px, uniform_list,
};

use super::{When, icon};
use crate::app::{Load, Root, Tile, TileKind};
use crate::theme;

impl Root {
    fn library_items(&self) -> Vec<Tile> {
        match &self.library {
            Load::Ready(tiles) => tiles
                .iter()
                .filter(|t| match self.lib_filter {
                    None => true,
                    Some(TileKind::Playlist) => matches!(t.kind, TileKind::Playlist | TileKind::Liked),
                    Some(k) => t.kind == k,
                })
                .cloned()
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn render_library(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.library_items();
        let count = items.len();
        let filter = self.lib_filter;

        let chip = |id: &'static str, label: &'static str, kind: TileKind, cx: &mut Context<Self>| {
            let active = filter == Some(kind);
            div()
                .id(id)
                .px_3()
                .py(px(6.))
                .rounded_full()
                .cursor_pointer()
                .text_sm()
                .when_else(
                    active,
                    |d| d.bg(theme::text()).text_color(gpui::black()),
                    |d| d.bg(theme::tile()).hover(|s| s.bg(theme::tile_hover())),
                )
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.lib_filter = if this.lib_filter == Some(kind) { None } else { Some(kind) };
                    cx.notify();
                }))
        };

        let body = match &self.library {
            Load::Loading => div()
                .p_4()
                .text_color(theme::subdued())
                .child("Loading your library…")
                .into_any_element(),
            Load::Failed(err) => div()
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().font_weight(FontWeight::BOLD).child("Couldn't load your library"))
                .child(div().text_xs().text_color(theme::subdued()).child(err.clone()))
                .into_any_element(),
            Load::Ready(_) => uniform_list(
                "library-list",
                count,
                cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                    let items = this.library_items();
                    range
                        .filter_map(|ix| items.get(ix).cloned().map(|t| (ix, t)))
                        .map(|(ix, tile)| this.render_library_row(ix, tile, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .flex_1()
            .px_2()
            .into_any_element(),
        };

        div()
            .w(px(300.))
            .flex_none()
            .h_full()
            .rounded_lg()
            .bg(theme::surface())
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .pt_3()
                    .pb_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .text_color(theme::subdued())
                            .font_weight(FontWeight::BOLD)
                            .text_base()
                            .child(icon("library", px(24.), theme::subdued()))
                            .child("Your Library"),
                    )
                    .child(
                        div()
                            .id("lib-plus")
                            .size(px(32.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(theme::elevated()))
                            .child(icon("plus", px(16.), theme::subdued())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .px_4()
                    .py_2()
                    .when(filter.is_some(), |d| {
                        d.child(
                            div()
                                .id("chip-clear")
                                .size(px(32.))
                                .rounded_full()
                                .bg(theme::tile())
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .child(icon("close", px(14.), theme::text()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.lib_filter = None;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(chip("chip-pl", "Playlists", TileKind::Playlist, cx))
                    .child(chip("chip-al", "Albums", TileKind::Album, cx))
                    .child(chip("chip-ar", "Artists", TileKind::Artist, cx)),
            )
            .child(body)
    }

    fn render_library_row(&mut self, ix: usize, tile: Tile, cx: &mut Context<Self>) -> gpui::AnyElement {
        let selected = *self.route() == tile.route;
        let playing_ctx = self.playback.is_current_context(&tile.route);
        let is_playing = playing_ctx && self.playback.playing;
        let cover = self.tile_cover(&tile, px(48.), px(4.), cx);
        let route = tile.route.clone();
        let play_route = tile.route.clone();

        div()
            .id(("lib-row", ix))
            .group("lib-row")
            .h(px(64.))
            .flex()
            .items_center()
            .gap_3()
            .p_2()
            .rounded_md()
            .cursor_pointer()
            .when_else(
                selected,
                |d| d.bg(theme::highlight()).hover(|s| s.bg(theme::press())),
                |d| d.hover(|s| s.bg(theme::row_hover())),
            )
            .child(cover)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_base()
                            .when(playing_ctx, |d| d.text_color(theme::green()))
                            .child(tile.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .text_color(theme::subdued())
                            .child(tile.subtitle.clone()),
                    ),
            )
            .when(is_playing, |d| d.child(icon("volume", px(16.), theme::green())))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                if ev.click_count() >= 2 {
                    this.play_route(&play_route, cx);
                } else {
                    this.navigate(route.clone(), window, cx);
                }
            }))
            .into_any_element()
    }
}
