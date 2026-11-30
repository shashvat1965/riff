//! Main view pages: Home, playlist/album/Liked Songs, artist, search.

use gpui::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, linear_color_stop,
    linear_gradient, list, px,
};

use super::{When, big_play, icon, icon_button};
use crate::api::Track;
use crate::app::{Load, Root, Route, Tile, TileKind, fmt_count, fmt_date, fmt_ms, fmt_total};
use crate::theme;

#[derive(Clone)]
pub enum RowSource {
    Collection(String),
    ArtistTop(String),
    Search,
}

#[derive(Clone, Copy)]
struct RowCols {
    cover: bool,
    album: bool,
    added: bool,
}

fn header_color(c: Option<Hsla>) -> Hsla {
    c.unwrap_or(Hsla { h: 0.0, s: 0.0, l: 0.33, a: 1.0 })
}

fn darken(c: Hsla, by: f32) -> Hsla {
    Hsla { l: (c.l * by).max(0.04), ..c }
}

fn with_alpha(c: Hsla, a: f32) -> Hsla {
    Hsla { a, ..c }
}

fn centered_message(title: &str, detail: Option<String>) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .child(div().text_xl().font_weight(FontWeight::BOLD).child(title.to_string()))
        .when(detail.is_some(), |d| {
            d.child(
                div()
                    .max_w(px(520.))
                    .text_sm()
                    .text_color(theme::subdued())
                    .child(detail.unwrap_or_default()),
            )
        })
        .into_any_element()
}

impl Root {
    pub fn render_main(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.route().clone() {
            Route::Home => self.render_home(cx),
            Route::Search => self.render_search(window, cx),
            Route::Artist(id) => self.render_artist(&id, cx),
            route => {
                let key = route.collection_key().unwrap();
                if !self.collections.contains_key(&key) {
                    self.ensure_loaded(&route, false, cx);
                }
                match self.collections.get(&key) {
                    Some(Load::Ready(c)) => {
                        let state = c.list.clone();
                        let key2 = key.clone();
                        list(
                            state,
                            cx.processor(move |this, ix: usize, _window, cx| {
                                this.render_collection_item(&key2, ix, cx)
                            }),
                        )
                        .size_full()
                        .into_any_element()
                    }
                    Some(Load::Failed(err)) => centered_message("Couldn't load this page", Some(err.clone())),
                    _ => centered_message("", None),
                }
            }
        }
    }

    // ---------------------------------------------------------------- home

    fn render_home(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (shortcuts, sections, top_tracks) = match &self.home {
            Load::Loading => return centered_message("", None),
            Load::Failed(err) => {
                return centered_message("Couldn't connect to Spotify", Some(err.clone()));
            }
            Load::Ready(h) => (
                h.shortcuts.clone(),
                vec![
                    ("Recently played", h.recent.clone()),
                    ("Your top artists", h.top_artists.clone()),
                    ("Your playlists", h.your_playlists.clone()),
                    ("Albums you saved", h.saved_albums.clone()),
                ],
                h.top_tracks.clone(),
            ),
        };

        let tint = shortcuts
            .first()
            .and_then(|t| self.image_color(t.image.as_deref(), cx))
            .map(|c| darken(c, 0.8))
            .unwrap_or(Hsla { h: 0.7, s: 0.3, l: 0.22, a: 1.0 });

        let greeting = greeting();
        let mut shortcut_rows = Vec::new();
        for (row_ix, chunk) in shortcuts.chunks(4).enumerate() {
            let mut row = div().flex().gap_2();
            for (i, tile) in chunk.iter().enumerate() {
                row = row.child(self.render_shortcut(row_ix * 4 + i, tile.clone(), cx));
            }
            for _ in chunk.len()..4 {
                row = row.child(div().flex_1());
            }
            shortcut_rows.push(row);
        }

        let mut content = div()
            .relative()
            .flex()
            .flex_col()
            .gap_8()
            .px_6()
            .pt_4()
            .pb_10()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .px_3()
                            .py(px(6.))
                            .rounded_full()
                            .bg(theme::text())
                            .text_color(gpui::black())
                            .child("All"),
                    )
                    .child(div().px_3().py(px(6.)).rounded_full().bg(theme::tile()).child("Music")),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_2xl().font_weight(FontWeight::BOLD).child(greeting))
                    .children(shortcut_rows),
            );

        for (sec_ix, (title, tiles)) in sections.into_iter().enumerate() {
            if tiles.is_empty() {
                continue;
            }
            content = content.child(self.render_card_section(sec_ix, title, &tiles, cx));
        }
        if !top_tracks.is_empty() {
            let tiles: Vec<Tile> = top_tracks
                .iter()
                .filter_map(|t| {
                    let album = t.album.as_ref()?;
                    Some(Tile {
                        title: t.name.clone().into(),
                        subtitle: t.artist_names().into(),
                        image: crate::api::pick_image(&album.images, 300),
                        route: Route::Album(album.id.clone()?),
                        kind: TileKind::Album,
                    })
                })
                .collect();
            content = content.child(self.render_card_section(9, "On repeat", &tiles, cx));
        }

        div()
            .id("home-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(332.))
                            .bg(linear_gradient(
                                180.,
                                linear_color_stop(tint, 0.),
                                linear_color_stop(theme::surface(), 1.),
                            )),
                    )
                    .child(content),
            )
            .into_any_element()
    }

    fn render_shortcut(&mut self, ix: usize, tile: Tile, cx: &mut Context<Self>) -> AnyElement {
        let cover = self.tile_cover(&tile, px(64.), px(4.), cx);
        let playing = self.playback.is_current_context(&tile.route) && self.playback.playing;
        let route = tile.route.clone();
        let play = tile.route.clone();
        div()
            .id(("shortcut", ix))
            .group("shortcut")
            .flex_1()
            .min_w_0()
            .h(px(64.))
            .flex()
            .items_center()
            .gap_3()
            .pr_2()
            .rounded_md()
            .overflow_hidden()
            .bg(theme::tile())
            .hover(|s| s.bg(theme::tile_hover()))
            .cursor_pointer()
            .child(div().rounded_l_md().overflow_hidden().child(cover))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).child(tile.title.clone()))
            .child(
                div()
                    .opacity(if playing { 1. } else { 0. })
                    .group_hover("shortcut", |s| s.opacity(1.))
                    .child(
                        big_play(("shortcut-play", ix), px(32.), playing).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.play_route(&play, cx)
                            },
                        )),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.navigate(route.clone(), window, cx)))
            .into_any_element()
    }

    fn render_card_section(&mut self, sec_ix: usize, title: &str, tiles: &[Tile], cx: &mut Context<Self>) -> AnyElement {
        let mut row = div().flex().gap_1().overflow_hidden().mx(px(-12.));
        for (i, tile) in tiles.iter().take(10).enumerate() {
            row = row.child(self.render_card(sec_ix * 100 + i, tile.clone(), cx));
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .child(div().text_2xl().font_weight(FontWeight::BOLD).child(title.to_string()))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme::subdued())
                            .child("Show all"),
                    ),
            )
            .child(row)
            .into_any_element()
    }

    pub fn render_card(&mut self, ix: usize, tile: Tile, cx: &mut Context<Self>) -> AnyElement {
        let size = px(160.);
        let cover = self.tile_cover(&tile, size, px(6.), cx);
        let playing = self.playback.is_current_context(&tile.route) && self.playback.playing;
        let route = tile.route.clone();
        let play = tile.route.clone();
        let artist = tile.kind == TileKind::Artist;
        div()
            .id(("card", ix))
            .group("card")
            .w(px(184.))
            .flex_none()
            .p_3()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(theme::card_hover()))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .relative()
                    .child(cover)
                    .child(
                        div()
                            .absolute()
                            .right(px(8.))
                            .bottom(px(8.))
                            .opacity(if playing { 1. } else { 0. })
                            .group_hover("card", |s| s.opacity(1.))
                            .child(big_play(("card-play", ix), px(48.), playing).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.play_route(&play, cx)
                                },
                            ))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().truncate().text_base().child(tile.title.clone()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme::subdued())
                            .line_clamp(2)
                            .when(artist, |d| d.truncate())
                            .child(tile.subtitle.clone()),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.navigate(route.clone(), window, cx)))
            .into_any_element()
    }

    // ---------------------------------------------------------- collection

    fn render_collection_item(&mut self, key: &str, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(Load::Ready(c)) = self.collections.get(key) else {
            return div().into_any_element();
        };
        let n = c.tracks.len();
        let cols = RowCols { cover: c.show_album_column, album: c.show_album_column, added: c.show_album_column };
        if ix == 0 {
            return self.render_collection_header(key, cols, cx);
        }
        if ix == n + 1 {
            let footer = c
                .tracks
                .first()
                .and_then(|t| t.album.as_ref())
                .and_then(|a| a.release_date.clone())
                .filter(|_| !c.show_album_column);
            return div()
                .h(px(120.))
                .px_8()
                .pt_6()
                .text_color(theme::subdued())
                .text_sm()
                .when(footer.is_some(), |d| d.child(fmt_date(&footer.unwrap_or_default())))
                .into_any_element();
        }
        let track = c.tracks[ix - 1].clone();
        self.render_track_row(RowSource::Collection(key.to_string()), ix - 1, &track, cols, cx)
    }

    fn render_collection_header(&mut self, key: &str, cols: RowCols, cx: &mut Context<Self>) -> AnyElement {
        let Some(Load::Ready(c)) = self.collections.get(key) else {
            return div().into_any_element();
        };
        let route = c.route.clone();
        let title = c.title.clone();
        let kind_label = c.kind_label.clone();
        let description = c.description.clone();
        let image = c.image.clone();
        let count = c.tracks.len();
        let meta = format!(
            "{} • {} songs, {}",
            c.owner_line,
            count,
            fmt_total(c.total_ms())
        );
        let liked = route == Route::Liked;
        let color = if liked {
            Hsla::from(gpui::rgb(0x5038a0))
        } else {
            header_color(self.image_color(image.as_deref(), cx))
        };
        let cover = if liked {
            super::liked_cover(px(232.), px(6.)).shadow_2xl().into_any_element()
        } else {
            div()
                .shadow_2xl()
                .child(self.cover(image.as_deref(), px(232.), px(6.), false, cx))
                .into_any_element()
        };
        let title_size = if title.len() > 40 { px(48.) } else if title.len() > 20 { px(64.) } else { px(88.) };
        let playing = self.playback.is_current_context(&route) && self.playback.playing;
        let play_route = route.clone();

        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(340.))
                    .flex()
                    .items_end()
                    .gap_6()
                    .px_6()
                    .pb_6()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(color, 0.),
                        linear_color_stop(darken(color, 0.6), 1.),
                    ))
                    .child(cover)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(kind_label))
                            .child(
                                div()
                                    .text_size(title_size)
                                    .line_height(title_size * 1.1)
                                    .font_weight(FontWeight::BLACK)
                                    .line_clamp(2)
                                    .child(title),
                            )
                            .when(description.is_some(), |d| {
                                d.child(
                                    div()
                                        .text_sm()
                                        .text_color(gpui::rgba(0xffffffb3))
                                        .line_clamp(2)
                                        .child(description.unwrap_or_default()),
                                )
                            })
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(meta)),
                    ),
            )
            .child(
                div()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(with_alpha(darken(color, 0.6), 0.6), 0.),
                        linear_color_stop(theme::surface(), 1.),
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_6()
                            .px_6()
                            .py_6()
                            .child(big_play("collection-play", px(56.), playing).on_click(cx.listener(
                                move |this, _, _, cx| this.play_route(&play_route, cx),
                            )))
                            .child(
                                icon_button("collection-shuffle", "shuffle", px(28.), self.playback.shuffle)
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_shuffle(cx))),
                            )
                            .child(icon_button("collection-more", "dots", px(28.), false)),
                    )
                    .child(table_header(cols)),
            )
            .into_any_element()
    }

    pub fn render_track_row(
        &mut self,
        source: RowSource,
        ix: usize,
        track: &Track,
        cols: RowCols,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = self.playback.current().is_some_and(|t| t.uri == track.uri);
        let playing = current && self.playback.playing;
        let liked = self.is_liked(track);
        let cover = cols
            .cover
            .then(|| self.cover(track.image(64).as_deref(), px(40.), px(4.), false, cx));
        let title_color = if current { theme::green() } else { theme::text() };
        let album = track.album.as_ref().map(|a| a.name.clone()).unwrap_or_default();
        let album_route = track.album.as_ref().and_then(|a| a.id.clone()).map(Route::Album);
        let added = track.added_at.as_deref().map(fmt_date).unwrap_or_default();
        let artists = track.artists.clone();
        let id_prefix: SharedString = match &source {
            RowSource::Collection(k) => format!("row-{k}").into(),
            RowSource::ArtistTop(id) => format!("top-{id}").into(),
            RowSource::Search => "search-row".into(),
        };
        let src_dbl = source.clone();
        let src_btn = source.clone();
        let track_id = track.id.clone();
        let menu_track = track.clone();

        let mut artist_line = div().truncate().text_sm().text_color(theme::subdued()).flex().gap_0();
        for (i, a) in artists.iter().enumerate() {
            if i > 0 {
                artist_line = artist_line.child(", ");
            }
            let route = a.id.clone().map(Route::Artist);
            artist_line = artist_line.child(
                div()
                    .id((SharedString::from(format!("{id_prefix}-artist-{i}")), ix))
                    .hover(|s| s.text_color(theme::text()).underline())
                    .child(a.name.clone())
                    .when(route.is_some(), |d| {
                        let route = route.clone().unwrap();
                        d.on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.navigate(route.clone(), window, cx)
                        }))
                    }),
            );
        }

        div()
            .id((id_prefix.clone(), ix))
            .group("track-row")
            .h(px(56.))
            .mx_6()
            .px_4()
            .flex()
            .items_center()
            .gap_4()
            .rounded_md()
            .hover(|s| s.bg(theme::row_hover()))
            .child(
                div()
                    .w(px(24.))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .text_base()
                    .text_color(if current { theme::green() } else { theme::subdued() })
                    .child(
                        div()
                            .group_hover("track-row", |s| s.opacity(0.))
                            .when_else(
                                playing,
                                |d| d.child(icon("equalizer", px(14.), theme::green())),
                                |d| d.child((ix + 1).to_string()),
                            ),
                    )
                    .child(
                        div()
                            .id((SharedString::from(format!("{id_prefix}-play")), ix))
                            .absolute()
                            .opacity(0.)
                            .group_hover("track-row", |s| s.opacity(1.))
                            .cursor_pointer()
                            .child(icon(if playing { "pause" } else { "play" }, px(14.), theme::text()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if playing {
                                    this.toggle_play(cx)
                                } else {
                                    this.play_from(&src_btn, ix, cx)
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .flex_grow()
                    .flex_basis(px(0.))
                    .flex_shrink()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_3()
                    .when(true, |d| match cover {
                        Some(c) => d.child(c),
                        None => d,
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_base()
                                    .text_color(title_color)
                                    .child(track.name.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .min_w_0()
                                    .when(track.explicit, |d| {
                                        d.child(
                                            div()
                                                .flex_none()
                                                .px(px(4.))
                                                .rounded(px(2.))
                                                .bg(theme::subdued())
                                                .text_color(gpui::black())
                                                .text_size(px(9.))
                                                .font_weight(FontWeight::BOLD)
                                                .child("E"),
                                        )
                                    })
                                    .child(artist_line),
                            ),
                    ),
            )
            .when(cols.album, |d| {
                d.child(
                    div()
                        .id((SharedString::from(format!("{id_prefix}-album")), ix))
                        .flex_grow()
                        .flex_basis(px(0.))
                        .min_w_0()
                        .truncate()
                        .text_color(theme::subdued())
                        .hover(|s| s.text_color(theme::text()).underline())
                        .child(album.clone())
                        .when(album_route.is_some(), |d| {
                            let r = album_route.clone().unwrap();
                            d.on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.navigate(r.clone(), window, cx)
                            }))
                        }),
                )
            })
            .when(cols.added, |d| {
                d.child(
                    div()
                        .w(px(140.))
                        .flex_none()
                        .truncate()
                        .text_color(theme::subdued())
                        .child(added.clone()),
                )
            })
            .child(
                div()
                    .w(px(96.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_4()
                    .child(
                        div()
                            .id((SharedString::from(format!("{id_prefix}-like")), ix))
                            .opacity(if liked { 1. } else { 0. })
                            .group_hover("track-row", |s| s.opacity(1.))
                            .cursor_pointer()
                            .child(icon(
                                if liked { "check_circle" } else { "heart" },
                                px(16.),
                                if liked { theme::green() } else { theme::subdued() },
                            ))
                            .when(track_id.is_some(), |d| {
                                let id = track_id.clone().unwrap();
                                d.on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_like(id.clone(), cx)
                                }))
                            }),
                    )
                    .child(
                        div()
                            .w(px(40.))
                            .text_right()
                            .text_color(theme::subdued())
                            .child(fmt_ms(track.duration_ms)),
                    ),
            )
            .on_mouse_down(gpui::MouseButton::Right, Root::menu_handler(menu_track, cx))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                if ev.click_count() >= 2 {
                    this.play_from(&src_dbl, ix, cx);
                }
            }))
            .into_any_element()
    }

    pub fn play_from(&mut self, source: &RowSource, ix: usize, cx: &mut Context<Self>) {
        let (tracks, ctx) = match source {
            RowSource::Collection(key) => match self.collections.get(key) {
                Some(Load::Ready(c)) => (c.tracks.clone(), Some((c.route.clone(), c.title.clone()))),
                _ => return,
            },
            RowSource::ArtistTop(id) => match self.artists.get(id) {
                Some(Load::Ready(p)) => (
                    p.top.clone(),
                    Some((Route::Artist(id.clone()), p.artist.name.clone().into())),
                ),
                _ => return,
            },
            RowSource::Search => match &self.search {
                Some(Load::Ready(r)) => (r.tracks.clone(), None),
                _ => return,
            },
        };
        self.play_tracks(tracks, ix, ctx, cx);
    }

    // -------------------------------------------------------------- artist

    fn render_artist(&mut self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        if !self.artists.contains_key(id) {
            self.ensure_loaded(&Route::Artist(id.to_string()), false, cx);
        }
        let (artist, top, albums) = match self.artists.get(id) {
            Some(Load::Ready(p)) => (p.artist.clone(), p.top.clone(), p.albums.clone()),
            Some(Load::Failed(e)) => return centered_message("Couldn't load this artist", Some(e.clone())),
            _ => return centered_message("", None),
        };
        let image = crate::api::pick_image(&artist.images, 640);
        let color = header_color(self.image_color(image.as_deref(), cx));
        let route = Route::Artist(id.to_string());
        let playing = self.playback.is_current_context(&route) && self.playback.playing;
        let followers = artist.followers.as_ref().and_then(|f| f.total).unwrap_or(0);
        let avatar = self.cover(image.as_deref(), px(232.), px(0.), true, cx);
        let cols = RowCols { cover: true, album: false, added: false };

        let mut popular = div().flex().flex_col();
        for (i, t) in top.iter().take(10).enumerate() {
            popular = popular.child(self.render_track_row(RowSource::ArtistTop(id.to_string()), i, t, cols, cx));
        }
        let tiles: Vec<Tile> = albums.iter().map(Tile::album).collect();
        let discography = (!tiles.is_empty()).then(|| self.render_card_section(50, "Discography", &tiles, cx));

        div()
            .id("artist-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .h(px(340.))
                    .flex()
                    .items_end()
                    .gap_6()
                    .px_6()
                    .pb_6()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(color, 0.),
                        linear_color_stop(darken(color, 0.6), 1.),
                    ))
                    .child(div().rounded_full().shadow_2xl().child(avatar))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("Artist"))
                            .child(
                                div()
                                    .text_size(px(88.))
                                    .line_height(px(96.))
                                    .font_weight(FontWeight::BLACK)
                                    .line_clamp(1)
                                    .child(artist.name.clone()),
                            )
                            .child(div().text_base().child(format!("{} followers", fmt_count(followers as u64)))),
                    ),
            )
            .child(
                div()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(with_alpha(darken(color, 0.6), 0.6), 0.),
                        linear_color_stop(theme::surface(), 1.),
                    ))
                    .flex()
                    .items_center()
                    .gap_6()
                    .p_6()
                    .child(big_play("artist-play", px(56.), playing).on_click(cx.listener(
                        move |this, _, _, cx| this.play_route(&route, cx),
                    )))
                    .child(
                        icon_button("artist-shuffle", "shuffle", px(28.), self.playback.shuffle)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_shuffle(cx))),
                    )
                    .child(
                        div()
                            .px_4()
                            .py(px(6.))
                            .rounded_full()
                            .border_1()
                            .border_color(theme::dim())
                            .font_weight(FontWeight::BOLD)
                            .child("Following"),
                    ),
            )
            .child(div().px_6().pb_2().text_2xl().font_weight(FontWeight::BOLD).child("Popular"))
            .child(popular)
            .when(discography.is_some(), |d| {
                d.child(div().px_6().pt_8().pb_10().child(discography.unwrap()))
            })
            .into_any_element()
    }

    // -------------------------------------------------------------- search

    fn render_search(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let results = match &self.search {
            None => {
                return centered_message(
                    "Search Spotify",
                    Some("Find songs, artists, albums and playlists.".into()),
                );
            }
            Some(Load::Loading) => return centered_message("", None),
            Some(Load::Failed(e)) => return centered_message("Search failed", Some(e.clone())),
            Some(Load::Ready(r)) => r.clone(),
        };
        if results.tracks.is_empty() && results.artists.is_empty() && results.albums.is_empty() {
            return centered_message(&format!("No results found for \"{}\"", self.search_query), None);
        }

        // Top result: the first artist if its name matches, else the first track.
        let q = self.search_query.trim().to_lowercase();
        let top_artist = results.artists.first().filter(|a| a.name.to_lowercase().starts_with(&q)).cloned();
        let top_card = if let Some(a) = top_artist {
            let tile = Tile::artist(&a);
            let cover = self.tile_cover(&tile, px(92.), px(6.), cx);
            let route = tile.route.clone();
            top_result_card(cover, tile.title.clone(), "Artist".into())
                .on_click(cx.listener(move |this, _, window, cx| this.navigate(route.clone(), window, cx)))
                .into_any_element()
        } else if let Some(t) = results.tracks.first().cloned() {
            let cover = self.cover(t.image(300).as_deref(), px(92.), px(6.), false, cx);
            top_result_card(cover, t.name.clone().into(), format!("Song • {}", t.artist_names()).into())
                .on_click(cx.listener(move |this, _, _, cx| this.play_from(&RowSource::Search, 0, cx)))
                .into_any_element()
        } else {
            div().into_any_element()
        };

        let cols = RowCols { cover: true, album: false, added: false };
        let mut songs = div().flex().flex_col().mx(px(-24.));
        for (i, t) in results.tracks.iter().take(4).enumerate() {
            songs = songs.child(self.render_track_row(RowSource::Search, i, t, cols, cx));
        }

        let mut page = div()
            .flex()
            .flex_col()
            .gap_8()
            .p_6()
            .child(
                div()
                    .flex()
                    .gap_6()
                    .child(
                        div()
                            .w(px(420.))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(div().text_2xl().font_weight(FontWeight::BOLD).child("Top result"))
                            .child(top_card),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(div().text_2xl().font_weight(FontWeight::BOLD).child("Songs"))
                            .child(songs),
                    ),
            );
        let sections: Vec<(&str, Vec<Tile>)> = vec![
            ("Artists", results.artists.iter().map(Tile::artist).collect()),
            ("Albums", results.albums.iter().map(Tile::album).collect()),
            ("Playlists", results.playlists.iter().map(Tile::playlist).collect()),
        ];
        for (i, (title, tiles)) in sections.into_iter().enumerate() {
            if !tiles.is_empty() {
                page = page.child(self.render_card_section(20 + i, title, &tiles, cx));
            }
        }
        div()
            .id("search-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(page)
            .into_any_element()
    }
}

fn top_result_card(cover: AnyElement, title: SharedString, subtitle: SharedString) -> gpui::Stateful<gpui::Div> {
    div()
        .id("top-result")
        .h(px(232.))
        .p_5()
        .rounded_lg()
        .bg(theme::elevated())
        .hover(|s| s.bg(theme::highlight()))
        .cursor_pointer()
        .flex()
        .flex_col()
        .gap_5()
        .child(cover)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_3xl().font_weight(FontWeight::BOLD).truncate().child(title))
                .child(div().text_sm().text_color(theme::subdued()).child(subtitle)),
        )
}

fn table_header(cols: RowCols) -> AnyElement {
    div()
        .h(px(36.))
        .mx_6()
        .px_4()
        .mb_2()
        .flex()
        .items_center()
        .gap_4()
        .border_b_1()
        .border_color(theme::divider())
        .text_sm()
        .text_color(theme::subdued())
        .child(div().w(px(24.)).flex_none().flex().justify_end().child("#"))
        .child(div().flex_grow().flex_basis(px(0.)).flex_shrink().min_w_0().child("Title"))
        .when(cols.album, |d| d.child(div().flex_grow().flex_basis(px(0.)).min_w_0().child("Album")))
        .when(cols.added, |d| d.child(div().w(px(140.)).flex_none().child("Date added")))
        .child(
            div()
                .w(px(96.))
                .flex_none()
                .flex()
                .justify_end()
                .pr(px(8.))
                .child(icon("clock", px(16.), theme::subdued())),
        )
        .into_any_element()
}

fn greeting() -> &'static str {
    // Local hour from the system clock via libc-free arithmetic is not
    // available; use UTC offset from the TZ-aware chrono-less approach:
    // keep it simple and neutral.
    "Good to see you"
}
