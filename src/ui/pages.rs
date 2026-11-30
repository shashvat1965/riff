//! Main view pages: Home, playlist/album/Liked Songs, artist, search.

use chrono::Timelike;
use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage, Window, div, img, linear_color_stop,
    linear_gradient, list, px,
};

use super::{When, big_play, icon, icon_button, skeleton};
use crate::api::{Track, pick_image};
use crate::app::{
    DiscoFilter, HomeData, Load, Root, Route, Tile, TileKind, fmt_count, fmt_date, fmt_ms, fmt_total,
};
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

// Layout constants (logical px) shared by the pages and the sticky header math.
const BAR_H: f32 = 64.;
const HEADER_H: f32 = 340.;
/// Play/shuffle row under a collection header (24 + 56 + 24).
const ACTION_H: f32 = 104.;
const BANNER_H: f32 = 380.;
const CARD_W: f32 = 184.;
const CARD_GAP: f32 = 4.;
const PAGE_PAD: f32 = 24.;
/// How many cards a "Show all" grid renders at most.
const GRID_CAP: usize = 120;

fn header_color(c: Option<Hsla>) -> Hsla {
    c.unwrap_or(Hsla { h: 0.0, s: 0.0, l: 0.33, a: 1.0 })
}

fn darken(c: Hsla, by: f32) -> Hsla {
    Hsla { l: (c.l * by).max(0.04), ..c }
}

fn with_alpha(c: Hsla, a: f32) -> Hsla {
    Hsla { a, ..c }
}

fn greeting_for_hour(hour: u32) -> &'static str {
    match hour {
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        _ => "Good evening",
    }
}

fn greeting() -> &'static str {
    greeting_for_hour(chrono::Local::now().hour())
}

/// How many 184px cards (4px apart) fit in a card row on a main panel of
/// `main_w`. The row bleeds 12px past the page padding on each side so the
/// first card's cover lines up with the heading.
pub fn cards_that_fit(main_w: f32) -> usize {
    let row_w = main_w - 2. * PAGE_PAD + 24.;
    (((row_w + CARD_GAP) / (CARD_W + CARD_GAP)).floor() as i64).max(1) as usize
}

/// Fade-in for the sticky bar: 0 until `start` px of scroll, 1 after 80px more.
fn bar_opacity(offset: f32, start: f32) -> f32 {
    ((offset - start) / 80.).clamp(0., 1.)
}

fn songs_line(count: usize, total_ms: u64) -> String {
    format!("{} {}, {}", count, if count == 1 { "song" } else { "songs" }, fmt_total(total_ms))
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

/// Home sections in display order: (route key, heading).
const HOME_SECTIONS: [(&str, &str); 5] = [
    ("recent", "Jump back in"),
    ("top-artists", "Your top artists"),
    ("playlists", "Your playlists"),
    ("albums", "Albums you saved"),
    ("on-repeat", "On repeat"),
];

fn home_tiles(h: &HomeData, key: &str) -> Vec<Tile> {
    match key {
        "recent" => h.recent.clone(),
        "top-artists" => h.top_artists.clone(),
        "playlists" => h.your_playlists.clone(),
        "albums" => h.saved_albums.clone(),
        "on-repeat" => {
            let mut seen = std::collections::HashSet::new();
            h.top_tracks
                .iter()
                .filter_map(|t| {
                    let album = t.album.as_ref()?;
                    let id = album.id.clone()?;
                    seen.insert(id.clone()).then(|| Tile {
                        title: t.name.clone().into(),
                        subtitle: t.artist_names().into(),
                        image: pick_image(&album.images, 300),
                        route: Route::Album(id),
                        kind: TileKind::Album,
                    })
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

fn chip(id: impl Into<gpui::ElementId>, label: &str, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py(px(6.))
        .rounded_full()
        .cursor_pointer()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .when_else(
            active,
            |d| d.bg(theme::text()).text_color(gpui::black()),
            |d| d.bg(theme::tile()).hover(|s| s.bg(theme::tile_hover())),
        )
        .child(label.to_string())
}

/// Own "verified artist" badge: a blue seal with a white tick.
fn verified_badge(size: f32) -> Div {
    div()
        .relative()
        .size(px(size))
        .flex_none()
        .child(
            div()
                .absolute()
                .top(px(size * 0.2))
                .left(px(size * 0.2))
                .size(px(size * 0.6))
                .rounded_full()
                .bg(gpui::white()),
        )
        .child(div().absolute().top_0().left_0().child(icon("verified", px(size), gpui::rgb(0x3d91f4))))
}

impl Root {
    /// Main panel width: window minus the 300px library and (optional) 320px
    /// now-playing panel plus the 8px gutters.
    fn estimate_main_w(&self, window: &Window) -> f32 {
        let vw = f32::from(window.viewport_size().width);
        let side = 16. + 300. + 8. + if self.right_panel { 320. + 8. } else { 0. };
        (vw - side).max(400.)
    }

    pub fn render_main(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.main_w = self.estimate_main_w(window);
        match self.route().clone() {
            Route::Home => self.render_home(cx),
            Route::Search => self.render_search(window, cx),
            Route::Artist(id) => self.render_artist(&id, cx),
            Route::Section(key) => self.render_section(&key, cx),
            route => self.render_collection_page(&route, cx),
        }
    }

    /// The 64px bar that fades in over a page once its big header scrolls away.
    fn sticky_bar(&self, id: &'static str, title: SharedString, color: Hsla, t: f32, route: Route, cx: &mut Context<Self>) -> AnyElement {
        let playing = self.playback.is_current_context(&route) && self.playback.playing;
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(BAR_H))
            .px_6()
            .flex()
            .items_center()
            .gap_4()
            .bg(color)
            .opacity(t)
            .child(big_play(id, px(48.), playing).on_click(cx.listener(move |this, _, _, cx| this.play_route(&route, cx))))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .child(title),
            )
            .into_any_element()
    }

    fn section_header(&self, title: &str, show_all: Option<Route>, id: impl Into<gpui::ElementId>, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_end()
            .justify_between()
            .child(div().text_2xl().font_weight(FontWeight::BOLD).child(title.to_string()))
            .when(show_all.is_some(), |d| {
                let route = show_all.clone().unwrap();
                d.child(
                    div()
                        .id(id.into())
                        .cursor_pointer()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::subdued())
                        .hover(|s| s.text_color(theme::text()).underline())
                        .child("Show all")
                        .on_click(cx.listener(move |this, _, window, cx| this.navigate(route.clone(), window, cx))),
                )
            })
    }

    // ---------------------------------------------------------------- home

    fn render_home(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (shortcuts, sections) = match &self.home {
            Load::Loading => return skeleton::home_page(),
            Load::Failed(err) => {
                return centered_message("Couldn't connect to Spotify", Some(err.clone()));
            }
            Load::Ready(h) => (
                h.shortcuts.clone(),
                HOME_SECTIONS
                    .iter()
                    .map(|(key, title)| (*key, *title, home_tiles(h, key)))
                    .collect::<Vec<_>>(),
            ),
        };

        let tint = shortcuts
            .first()
            .and_then(|t| self.image_color(t.image.as_deref(), cx))
            .map(|c| darken(c, 0.8))
            .unwrap_or(Hsla { h: 0.7, s: 0.3, l: 0.22, a: 1.0 });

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
                    .child(chip("home-chip-all", "All", true))
                    .child(chip("home-chip-music", "Music", false)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(div().text_3xl().font_weight(FontWeight::BOLD).child(greeting()))
                    .child(div().flex().flex_col().gap_2().children(shortcut_rows)),
            );

        for (sec_ix, (key, title, tiles)) in sections.into_iter().enumerate() {
            if tiles.is_empty() {
                continue;
            }
            let show_all = (tiles.len() > cards_that_fit(self.main_w)).then(|| Route::Section(key.to_string()));
            content = content.child(self.render_card_row(sec_ix, title, &tiles, show_all, cx));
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
        let cover = self.tile_cover(&tile, px(48.), px(0.), cx);
        let playing = self.playback.is_current_context(&tile.route) && self.playback.playing;
        let route = tile.route.clone();
        let play = tile.route.clone();
        div()
            .id(("shortcut", ix))
            .group("shortcut")
            .flex_1()
            .min_w_0()
            .h(px(48.))
            .flex()
            .items_center()
            .gap_3()
            .pr_2()
            .rounded(px(4.))
            .overflow_hidden()
            .bg(theme::tile())
            .hover(|s| s.bg(theme::tile_hover()))
            .cursor_pointer()
            .child(div().flex_none().overflow_hidden().child(cover))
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

    /// One row of cards: as many as fit the panel width. Kept for search.
    pub fn render_card_section(&mut self, sec_ix: usize, title: &str, tiles: &[Tile], cx: &mut Context<Self>) -> AnyElement {
        self.render_card_row(sec_ix, title, tiles, None, cx)
    }

    fn card_row_el(&mut self, sec_ix: usize, tiles: &[Tile], cx: &mut Context<Self>) -> Div {
        let mut row = div().flex().gap_1().overflow_hidden().mx(px(-12.));
        for (i, tile) in tiles.iter().take(cards_that_fit(self.main_w)).enumerate() {
            row = row.child(self.render_card(sec_ix * 100 + i, tile.clone(), cx));
        }
        row
    }

    fn render_card_row(
        &mut self,
        sec_ix: usize,
        title: &str,
        tiles: &[Tile],
        show_all: Option<Route>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = self.card_row_el(sec_ix, tiles, cx);
        let header = self.section_header(title, show_all, ("show-all-sec", sec_ix), cx);
        div().flex().flex_col().gap_2().child(header).child(row).into_any_element()
    }

    pub fn render_card(&mut self, ix: usize, tile: Tile, cx: &mut Context<Self>) -> AnyElement {
        let size = px(160.);
        let artist = tile.kind == TileKind::Artist;
        let cover = self.tile_cover(&tile, size, px(6.), cx);
        let playing = self.playback.is_current_context(&tile.route) && self.playback.playing;
        let route = tile.route.clone();
        let play = tile.route.clone();
        div()
            .id(("card", ix))
            .group("card")
            .w(px(CARD_W))
            .flex_none()
            .p_3()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(theme::card_hover()))
            .flex()
            .flex_col()
            .gap_3()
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
                    .when(artist, |d| d.text_center())
                    .child(div().truncate().text_base().font_weight(FontWeight::BOLD).child(tile.title.clone()))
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

    // ------------------------------------------------------------- section

    /// Title + tiles behind a "Show all" route, or a placeholder element while
    /// the data is still loading.
    fn section_tiles(&mut self, key: &str, cx: &mut Context<Self>) -> Result<(String, Vec<Tile>), AnyElement> {
        if let Some((kind, id)) = key.split_once(':') {
            if !self.artists.contains_key(id) {
                self.ensure_loaded(&Route::Artist(id.to_string()), false, cx);
            }
            return match self.artists.get(id) {
                Some(Load::Ready(p)) => Ok(match kind {
                    "related" => ("Fans also like".into(), p.related.iter().map(Tile::artist).collect()),
                    _ => ("Discography".into(), p.albums.iter().map(Tile::album).collect()),
                }),
                Some(Load::Failed(e)) => Err(centered_message("Couldn't load this page", Some(e.clone()))),
                _ => Err(skeleton::grid_page()),
            };
        }
        match &self.home {
            Load::Ready(h) => {
                let title = HOME_SECTIONS.iter().find(|(k, _)| *k == key).map(|(_, t)| *t).unwrap_or("Home");
                Ok((title.to_string(), home_tiles(h, key)))
            }
            Load::Failed(e) => Err(centered_message("Couldn't connect to Spotify", Some(e.clone()))),
            Load::Loading => Err(skeleton::grid_page()),
        }
    }

    fn render_section(&mut self, key: &str, cx: &mut Context<Self>) -> AnyElement {
        let (title, tiles) = match self.section_tiles(key, cx) {
            Ok(x) => x,
            Err(el) => return el,
        };
        let mut grid = div().flex().flex_wrap().gap_1().mx(px(-12.));
        for (i, tile) in tiles.into_iter().take(GRID_CAP).enumerate() {
            grid = grid.child(self.render_card(i, tile, cx));
        }
        div()
            .id(SharedString::from(format!("section-{key}")))
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .px_6()
                    .pt_6()
                    .pb_10()
                    .child(div().text_3xl().font_weight(FontWeight::BOLD).child(title))
                    .child(grid),
            )
            .into_any_element()
    }

    // ---------------------------------------------------------- collection

    fn render_collection_page(&mut self, route: &Route, cx: &mut Context<Self>) -> AnyElement {
        let key = route.collection_key().unwrap();
        if !self.collections.contains_key(&key) {
            self.ensure_loaded(route, false, cx);
        }
        let (state, title, image, cols) = match self.collections.get(&key) {
            Some(Load::Ready(c)) => (
                c.list.clone(),
                c.title.clone(),
                c.image.clone(),
                RowCols { cover: c.show_album_column, album: c.show_album_column, added: c.show_album_column },
            ),
            Some(Load::Failed(err)) => return centered_message("Couldn't load this page", Some(err.clone())),
            _ => return skeleton::collection_page(),
        };
        let top = state.logical_scroll_top();
        let offset = if top.item_ix > 0 { f32::MAX } else { f32::from(top.offset_in_item) };
        let color = if *route == Route::Liked {
            Hsla::from(gpui::rgb(0x5038a0))
        } else {
            header_color(self.image_color(image.as_deref(), cx))
        };
        let t = bar_opacity(offset, HEADER_H - BAR_H - 60.);
        let show_table = offset >= HEADER_H + ACTION_H - BAR_H;

        let key2 = key.clone();
        let mut page = div().relative().size_full().child(
            list(
                state,
                cx.processor(move |this, ix: usize, _window, cx| this.render_collection_item(&key2, ix, cx)),
            )
            .size_full(),
        );
        if show_table {
            page = page.child(
                div().absolute().top(px(BAR_H)).left_0().right_0().bg(theme::surface()).child(table_header(cols)),
            );
        }
        if t > 0. {
            page = page.child(self.sticky_bar("collection-sticky-play", title, color, t, route.clone(), cx));
        }
        page.into_any_element()
    }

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
            let footer = c.footer.clone();
            let more_by = c.more_by.clone();
            let artist = c.album_artist.clone();
            return self.render_collection_footer(footer, more_by, artist, cx);
        }
        let track = c.tracks[ix - 1].clone();
        self.render_track_row(RowSource::Collection(key.to_string()), ix - 1, &track, cols, cx)
    }

    fn render_collection_footer(
        &mut self,
        footer: Vec<String>,
        more_by: Vec<Tile>,
        artist: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut lines = div().flex().flex_col().gap(px(2.)).text_color(theme::subdued());
        for (i, line) in footer.iter().enumerate() {
            lines = lines.child(div().text_size(if i == 0 { px(14.) } else { px(11.) }).child(line.clone()));
        }
        let more = match (more_by.is_empty(), artist) {
            (false, Some((id, name))) => {
                let show_all = (more_by.len() > cards_that_fit(self.main_w)).then(|| Route::Section(format!("disco:{id}")));
                Some(self.render_card_row(300, &format!("More by {name}"), &more_by, show_all, cx))
            }
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .gap_8()
            .px_6()
            .pt_6()
            .pb_10()
            .child(div().px_4().child(lines))
            .when(more.is_some(), |d| d.child(more.unwrap_or_else(|| div().into_any_element())))
            .into_any_element()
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
        let songs = songs_line(count, c.total_ms());
        let owner_line = c.owner_line.clone();
        let album_artist = c.album_artist.clone();
        let avatar_url = c.avatar.clone();
        let year = c.year.clone();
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

        // Albums: avatar + artist link • year • N songs, X min. Others: owner • N songs, X min.
        let meta = if let Some((artist_id, artist_name)) = album_artist {
            let avatar = self.cover(avatar_url.as_deref(), px(24.), px(12.), true, cx);
            let artist_route = Route::Artist(artist_id);
            let rest = match year {
                Some(y) => format!(" • {y} • {songs}"),
                None => format!(" • {songs}"),
            };
            div()
                .flex()
                .items_center()
                .gap_1()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(div().mr_1().child(avatar))
                .child(
                    div()
                        .id("album-artist-link")
                        .cursor_pointer()
                        .font_weight(FontWeight::BOLD)
                        .hover(|s| s.underline())
                        .child(artist_name)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.navigate(artist_route.clone(), window, cx)
                        })),
                )
                .child(div().child(rest))
        } else {
            div()
                .flex()
                .items_center()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(format!("{owner_line} • {songs}"))
        };

        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(HEADER_H))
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
                            .child(meta),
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
                            .h(px(ACTION_H))
                            .flex()
                            .items_center()
                            .gap_6()
                            .px_6()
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
        let (artist, top, albums, related) = match self.artists.get(id) {
            Some(Load::Ready(p)) => (p.artist.clone(), p.top.clone(), p.albums.clone(), p.related.clone()),
            Some(Load::Failed(e)) => return centered_message("Couldn't load this artist", Some(e.clone())),
            _ => return skeleton::artist_page(),
        };
        let (scroll, expanded, filter) = {
            let ui = self.artist_ui.entry(id.to_string()).or_default();
            (ui.scroll.clone(), ui.expanded, ui.filter)
        };
        let image = pick_image(&artist.images, 640);
        let color = header_color(self.image_color(image.as_deref(), cx));
        let banner_image = self.image(image.as_deref(), cx);
        let route = Route::Artist(id.to_string());
        let playing = self.playback.is_current_context(&route) && self.playback.playing;
        let followers = artist.followers.as_ref().and_then(|f| f.total).unwrap_or(0);
        let cols = RowCols { cover: true, album: false, added: false };

        let offset = -f32::from(scroll.offset().y);
        let t = bar_opacity(offset, BANNER_H - BAR_H - 60.);

        // Banner: full-bleed artist image, dark gradient, name bottom-left.
        let name_size = if artist.name.chars().count() > 18 { px(64.) } else { px(96.) };
        let banner = div()
            .relative()
            .h(px(BANNER_H))
            .flex_none()
            .overflow_hidden()
            .bg(linear_gradient(
                180.,
                linear_color_stop(color, 0.),
                linear_color_stop(darken(color, 0.6), 1.),
            ))
            .when(banner_image.is_some(), |d| {
                d.child(
                    img(banner_image.clone().unwrap())
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                )
            })
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(with_alpha(gpui::black(), 0.05), 0.),
                        linear_color_stop(with_alpha(gpui::black(), 0.8), 1.),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .bottom_0()
                    .right_0()
                    .px_6()
                    .pb_6()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(verified_badge(24.))
                            .child("Verified Artist"),
                    )
                    .child(
                        div()
                            .text_size(name_size)
                            .line_height(name_size * 1.05)
                            .font_weight(FontWeight::BLACK)
                            .line_clamp(1)
                            .child(artist.name.clone()),
                    )
                    .child(div().text_base().child(format!("{} followers", fmt_count(followers as u64)))),
            );

        let shown = if expanded { 10 } else { 5 };
        let mut popular = div().flex().flex_col();
        for (i, t) in top.iter().take(shown).enumerate() {
            popular = popular.child(self.render_track_row(RowSource::ArtistTop(id.to_string()), i, t, cols, cx));
        }
        let toggle = (top.len() > 5).then(|| {
            let aid = id.to_string();
            div()
                .id("popular-toggle")
                .mx_6()
                .px_4()
                .py_2()
                .cursor_pointer()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .text_color(theme::subdued())
                .hover(|s| s.text_color(theme::text()))
                .child(if expanded { "Show less" } else { "See more" })
                .on_click(cx.listener(move |this, _, _, cx| {
                    let ui = this.artist_ui.entry(aid.clone()).or_default();
                    ui.expanded = !ui.expanded;
                    cx.notify();
                }))
        });

        // Discography with filter chips.
        let kind_of = |a: &crate::api::Album| a.album_type.clone().unwrap_or_default();
        let tiles: Vec<Tile> = albums
            .iter()
            .filter(|a| match filter {
                DiscoFilter::Popular => true,
                DiscoFilter::Albums => kind_of(a) == "album",
                DiscoFilter::Singles => kind_of(a) == "single",
            })
            .map(Tile::album)
            .collect();
        let chips = div().flex().gap_2().children([
            (DiscoFilter::Popular, "Popular releases", "disco-chip-popular"),
            (DiscoFilter::Albums, "Albums", "disco-chip-albums"),
            (DiscoFilter::Singles, "Singles and EPs", "disco-chip-singles"),
        ].map(|(f, label, cid)| {
            let aid = id.to_string();
            chip(cid, label, filter == f).on_click(cx.listener(move |this, _, _, cx| {
                this.artist_ui.entry(aid.clone()).or_default().filter = f;
                cx.notify();
            }))
        }));
        let discography = (!albums.is_empty()).then(|| {
            let show_all = (tiles.len() > cards_that_fit(self.main_w)).then(|| Route::Section(format!("disco:{id}")));
            let header = self.section_header("Discography", show_all, "show-all-disco", cx);
            let row = self.card_row_el(50, &tiles, cx);
            div().flex().flex_col().gap_3().child(header).child(chips).child(row)
        });
        let fans = (!related.is_empty()).then(|| {
            let tiles: Vec<Tile> = related.iter().map(Tile::artist).collect();
            let show_all = (tiles.len() > cards_that_fit(self.main_w)).then(|| Route::Section(format!("related:{id}")));
            self.render_card_row(60, "Fans also like", &tiles, show_all, cx)
        });

        let play_route = route.clone();
        let content = div()
            .id(SharedString::from(format!("artist-scroll-{id}")))
            .track_scroll(&scroll)
            .size_full()
            .overflow_y_scroll()
            .child(banner)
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
                        move |this, _, _, cx| this.play_route(&play_route, cx),
                    )))
                    .child(
                        icon_button("artist-shuffle", "shuffle", px(28.), self.playback.shuffle)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_shuffle(cx))),
                    )
                    .child(
                        div()
                            .id("artist-follow")
                            .px_4()
                            .py(px(6.))
                            .rounded_full()
                            .border_1()
                            .border_color(theme::dim())
                            .hover(|s| s.border_color(theme::text()))
                            .cursor_pointer()
                            .font_weight(FontWeight::BOLD)
                            .child("Following"),
                    ),
            )
            .child(div().px_6().pb_2().text_2xl().font_weight(FontWeight::BOLD).child("Popular"))
            .child(popular)
            .children(toggle)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_8()
                    .px_6()
                    .pt_8()
                    .pb_10()
                    .children(discography)
                    .children(fans),
            );

        let mut page = div().relative().size_full().child(content);
        if t > 0. {
            page = page.child(self.sticky_bar("artist-sticky-play", artist.name.clone().into(), color, t, route, cx));
        }
        page.into_any_element()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greeting_by_hour() {
        assert_eq!(greeting_for_hour(0), "Good evening");
        assert_eq!(greeting_for_hour(4), "Good evening");
        assert_eq!(greeting_for_hour(5), "Good morning");
        assert_eq!(greeting_for_hour(11), "Good morning");
        assert_eq!(greeting_for_hour(12), "Good afternoon");
        assert_eq!(greeting_for_hour(17), "Good afternoon");
        assert_eq!(greeting_for_hour(18), "Good evening");
        assert_eq!(greeting_for_hour(23), "Good evening");
    }

    #[test]
    fn cards_fit_width() {
        // 184 + 4 per extra card; the row is 24px wider than content width.
        assert_eq!(cards_that_fit(100.), 1);
        // 8 cards need 8*184 + 7*4 = 1500 -> main_w = 1500 + 48 - 24
        assert_eq!(cards_that_fit(1524.), 8);
        assert_eq!(cards_that_fit(1523.), 7);
    }

    #[test]
    fn sticky_bar_fade() {
        assert_eq!(bar_opacity(0., 216.), 0.);
        assert_eq!(bar_opacity(216., 216.), 0.);
        assert!((bar_opacity(256., 216.) - 0.5).abs() < 1e-6);
        assert_eq!(bar_opacity(400., 216.), 1.);
        assert_eq!(bar_opacity(f32::MAX, 216.), 1.);
    }

    #[test]
    fn songs_pluralise() {
        assert!(songs_line(1, 61_000).starts_with("1 song,"));
        assert!(songs_line(12, 3_600_000).starts_with("12 songs, 1 hr"));
    }
}
