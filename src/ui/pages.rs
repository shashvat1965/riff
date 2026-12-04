//! Main view pages: Home, playlist/album/Liked Songs, artist, search.

use chrono::Timelike;
use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage, Window, div, img, linear_color_stop,
    linear_gradient, list, px,
};

use super::{PopupKind, When, big_play, icon, icon_button, skeleton};
use crate::api::{Track, pick_image};
use crate::app::{
    DiscoFilter, HomeData, HomeFilter, Load, Root, Route, Tile, TileKind, fmt_count, fmt_date, fmt_ms, fmt_total,
};
use crate::theme;

#[derive(Clone)]
pub enum RowSource {
    Collection(String),
    ArtistTop(String),
    Search,
    /// The Episodes row of search results.
    SearchEpisodes,
}

#[derive(Clone, Copy)]
pub(super) struct RowCols {
    pub(super) cover: bool,
    pub(super) album: bool,
    pub(super) added: bool,
}

impl RowCols {
    /// Spotify drops "Date added" first, then "Album", as the panel narrows.
    pub(super) fn for_width(show: bool, main_w: f32) -> Self {
        RowCols { cover: show, album: show && main_w >= 560., added: show && main_w >= 780. }
    }
}

/// Flexible table column weights (Spotify: Title 6fr, Album 4fr).
fn grow(mut d: Div, w: f32) -> Div {
    d.style().flex_grow = Some(w);
    d
}

// Layout constants (logical px) shared by the pages and the sticky header math.
const BAR_H: f32 = 64.;
/// Track table: index column, last (like/duration/more) column minimum, more slot.
const INDEX_W: f32 = 16.;
const LAST_MIN_W: f32 = 120.;
const DOTS_W: f32 = 16.;
/// The darker tone a collection header fades into (Spotify: ~0.45 lightness).
const HEADER_SHADE: f32 = 0.45;
const BANNER_H: f32 = 380.;
const CARD_W: f32 = 184.;
const CARD_MIN_W: f32 = 176.;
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
    card_grid(main_w).0
}

/// Auto-fill card grid like Spotify's: as many columns as fit at a 176px
/// minimum, then stretched evenly to fill the row. Returns (columns, card width).
pub fn card_grid(main_w: f32) -> (usize, f32) {
    let row_w = main_w - 2. * PAGE_PAD + 24.;
    let n = (((row_w + CARD_GAP) / (CARD_MIN_W + CARD_GAP)).floor() as i64).max(1) as usize;
    let w = (row_w - CARD_GAP * (n as f32 - 1.)) / n as f32;
    (n, w)
}

/// Fade-in for the sticky bar: 0 until `start` px of scroll, 1 after 80px more.
fn bar_opacity(offset: f32, start: f32) -> f32 {
    ((offset - start) / 80.).clamp(0., 1.)
}

/// Spotify's `--content-spacing`: 16px on a 600px panel up to 24px at 1024px.
/// Collection pages use it for the side padding and the header/action-bar gaps.
fn content_spacing(main_w: f32) -> f32 {
    (16. + (main_w - 600.) * 8. / 424.).clamp(16., 24.)
}

/// Collection header band, cover bottom + spacing. Spotify's CSS:
/// `height: min(30vh, fluid)` with `min-height: min-fluid-large`, where fluid
/// runs 186→336px and min-fluid-large 216→276px over a 600→1024px panel
/// (236px at 742, 270px at 916, as measured). 30vh is taken on a 900px window.
fn header_height(main_w: f32) -> f32 {
    let ramp = |from: f32, span: f32| (from + (main_w - 600.) * span / 424.).clamp(from, from + span);
    ramp(186., 150.).min(270.).max(ramp(216., 60.))
}

/// Play/shuffle row under a collection header: spacing, 56px play, spacing.
fn action_height(main_w: f32) -> f32 {
    56. + 2. * content_spacing(main_w)
}

/// Spotify's header cover: 128px on a 600px panel, growing to 232px at 1024px.
fn header_cover_size(main_w: f32) -> f32 {
    (128. + (main_w - 600.) * 104. / 424.).clamp(128., 232.)
}

/// Spotify sizes a header title to the largest of 96/72/48px whose one-line
/// width fits, and lets 32px wrap. `width(size)` measures the title at a size.
fn header_title_size(avail: f32, width: impl Fn(f32) -> f32) -> f32 {
    [96., 72., 48.].into_iter().find(|&s| width(s) <= avail).unwrap_or(32.)
}

/// One-line width of `text` in the header title font (no kerning: close enough to pick a size).
fn title_width(text: &str, size: f32, cx: &gpui::App) -> f32 {
    let ts = cx.text_system();
    let font = gpui::Font { weight: FontWeight::EXTRA_BOLD, ..gpui::font(theme::FONT) };
    let id = ts.resolve_font(&font);
    text.chars().filter_map(|c| ts.advance(id, px(size), c).ok()).map(|a| f32::from(a.width)).sum()
}

/// "Date added" like Spotify: relative for the last four weeks, a date before.
fn fmt_added(iso: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(iso) else {
        return fmt_date(iso);
    };
    let secs = (now - at.with_timezone(&chrono::Utc)).num_seconds();
    let ago = |n: i64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match secs {
        s if s < 0 => fmt_date(iso),
        s if s < 60 => ago(s.max(1), "second"),
        s if s < 3600 => ago(s / 60, "minute"),
        s if s < 86_400 => ago(s / 3600, "hour"),
        s if s < 7 * 86_400 => ago(s / 86_400, "day"),
        s if s < 30 * 86_400 => ago(s / (7 * 86_400), "week"),
        _ => fmt_date(iso),
    }
}

fn songs_line(count: usize, total_ms: u64) -> String {
    format!("{}, {}", songs_count(count), fmt_total(total_ms))
}

/// "3,106 songs", grouped like Spotify.
fn songs_count(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    format!("{grouped} {}", if count == 1 { "song" } else { "songs" })
}

pub(super) fn centered_message(title: &str, detail: Option<String>) -> AnyElement {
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
const HOME_SECTIONS: [(&str, &str); 7] = [
    ("recent", "Jump back in"),
    ("made-for-you", "Made For You"),
    ("top-artists", "Your top artists"),
    ("playlists", "Your playlists"),
    ("your-shows", "Your shows"),
    ("albums", "Albums you saved"),
    ("on-repeat", "On repeat"),
];

fn home_tiles(h: &HomeData, key: &str) -> Vec<Tile> {
    match key {
        "recent" => h.recent.clone(),
        "made-for-you" => h.made_for_you.clone(),
        "top-artists" => h.top_artists.clone(),
        "playlists" => h.your_playlists.clone(),
        "albums" => h.saved_albums.clone(),
        "your-shows" => h.your_shows.clone(),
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
        .rounded_full()
        .cursor_pointer()
        .h(px(32.))
        .flex()
        .items_center()
        .text_sm()
        .when_else(
            active,
            |d| d.bg(theme::text()).text_color(gpui::black()),
            |d| d.bg(with_alpha(gpui::white(), 0.1)).hover(|s| s.bg(with_alpha(gpui::white(), 0.16))),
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
        let side = 16. + 300. + 8. + (320. + 8.) * self.panel_v;
        (vw - side).max(400.)
    }

    pub fn render_main(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.main_w = self.estimate_main_w(window);
        if self.lyrics_view {
            return self.render_lyrics_page(window, cx);
        }
        match self.route().clone() {
            Route::Home => self.render_home(cx),
            Route::Search => self.render_search(window, cx),
            Route::Artist(id) => self.render_artist(&id, cx),
            Route::Section(key) => self.render_section(&key, cx),
            Route::Episode(id) => self.render_episode_page(&id, cx),
            Route::Browse(uri) => self.render_browse_page(&uri, cx),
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
        let cols = (((self.main_w - 2. * PAGE_PAD + 8.) / 208.).floor() as usize).clamp(2, 4);
        let shown = if cols == 3 { 6 } else { 8 };
        let shortcuts: Vec<_> = shortcuts.into_iter().take(shown).collect();
        for (row_ix, chunk) in shortcuts.chunks(cols).enumerate() {
            let mut row = div().flex().gap_2();
            for (i, tile) in chunk.iter().enumerate() {
                row = row.child(self.render_shortcut(row_ix * cols + i, tile.clone(), cx));
            }
            for _ in chunk.len()..cols {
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
            .child({
                let mut chips = div().flex().gap_2();
                for (i, (label, f)) in
                    [("All", HomeFilter::All), ("Music", HomeFilter::Music), ("Podcasts", HomeFilter::Podcasts)]
                        .into_iter()
                        .enumerate()
                {
                    chips = chips.child(chip(("home-chip", i), label, self.home_filter == f).on_click(cx.listener(
                        move |this, _, _, cx| {
                            // Like Spotify: picking the active chip again goes back to All.
                            this.home_filter = if this.home_filter == f { HomeFilter::All } else { f };
                            if this.home_filter == HomeFilter::Podcasts {
                                this.ensure_podcast_rows(cx);
                            }
                            cx.notify();
                        },
                    )));
                }
                chips
            })
            .when(self.home_filter != HomeFilter::Podcasts, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(div().text_3xl().font_weight(FontWeight::BOLD).child(greeting()))
                        .child(div().flex().flex_col().gap_2().children(shortcut_rows)),
                )
            });

        let filter = self.home_filter;
        if filter == HomeFilter::Podcasts {
            content = self.podcast_home_rows(content, &sections, cx);
        }
        for (sec_ix, (key, title, tiles)) in sections.into_iter().enumerate() {
            // "Music" leaves out your own playlists and podcasts.
            if filter == HomeFilter::Music && matches!(key, "playlists" | "your-shows") {
                continue;
            }
            if filter == HomeFilter::Podcasts {
                break;
            }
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

    /// Home under the Podcasts chip: your shows, then topic rows.
    fn podcast_home_rows(&mut self, mut content: Div, sections: &[(&str, &str, Vec<Tile>)], cx: &mut Context<Self>) -> Div {
        let yours = sections.iter().find(|(k, _, _)| *k == "your-shows").map(|(_, _, t)| t.clone()).unwrap_or_default();
        if !yours.is_empty() {
            let show_all = (yours.len() > cards_that_fit(self.main_w)).then(|| Route::Section("your-shows".into()));
            content = content.child(self.render_card_row(400, "Your shows", &yours, show_all, cx));
        }
        match self.podcast_rows.clone() {
            Some(Load::Ready(rows)) => {
                for (i, (title, tiles)) in rows.iter().enumerate() {
                    content = content.child(self.render_card_row(401 + i, title, tiles, None, cx));
                }
            }
            Some(Load::Failed(err)) => {
                content = content.child(centered_message("Couldn't load podcasts", Some(err)));
            }
            _ => content = content.child(skeleton::card_rows(2)),
        }
        content
    }

    fn render_shortcut(&mut self, ix: usize, tile: Tile, cx: &mut Context<Self>) -> AnyElement {
        let cover = self.tile_cover(&tile, px(48.), px(0.), cx);
        let playing = self.playback.is_current_context(&tile.route) && self.playback.playing;
        let route = tile.route.clone();
        let play = tile.route.clone();
        let hkey: SharedString = format!("shortcut-{ix}").into();
        let ht = self.hover_t(&hkey);
        div()
            .id(("shortcut", ix))
            .on_hover(self.on_hover_fade(hkey, cx))
            .group("shortcut")
            .flex_1()
            .min_w_0()
            .h(px(48.))
            .flex()
            .items_center()
            .relative()
            .gap_3()
            .pr_3()
            .rounded(px(4.))
            .overflow_hidden()
            .bg(super::mix(theme::tile(), theme::tile_hover(), ht))
            .cursor_pointer()
            .child(div().flex_none().overflow_hidden().child(cover))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .max_h(px(44.))
                    .overflow_hidden()
                    .line_height(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .line_clamp(2)
                    .child(tile.title.clone()),
            )
            .child(
                div()
                    .absolute()
                    .right(px(8.))
                    .top(px(8.))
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
        let (n, w) = card_grid(self.main_w);
        for (i, tile) in tiles.iter().take(n).enumerate() {
            row = row.child(self.render_card_w(sec_ix * 100 + i, tile.clone(), w, cx));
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
        self.render_card_w(ix, tile, CARD_W, cx)
    }

    pub fn render_card_w(&mut self, ix: usize, tile: Tile, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let size = px(width - 24.);
        let artist = tile.kind == TileKind::Artist;
        let playable = tile.kind != TileKind::Page;
        let cover = self.tile_cover(&tile, size, px(6.), cx);
        let playing = self.playback.is_current_context(&tile.route) && self.playback.playing;
        let route = tile.route.clone();
        let play = tile.route.clone();
        let hkey: SharedString = format!("card-{ix}").into();
        let ht = self.hover_t(&hkey);
        // Spotify's play button fades in and rises a little as you hover.
        let reveal = if playing { 1. } else if playable { ht } else { 0. };
        div()
            .id(("card", ix))
            .on_hover(self.on_hover_fade(hkey, cx))
            .group("card")
            .w(px(width))
            .flex_none()
            .p_3()
            .rounded_md()
            .cursor_pointer()
            .bg(super::fade(theme::card_hover(), ht))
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
                            .bottom(px(8. * reveal))
                            .opacity(reveal)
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
                    .child(div().w(px(width - 24.)).truncate().text_base().child(tile.title.clone()))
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
                RowCols::for_width(c.show_album_column, self.main_w),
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
        let header_h = header_height(self.main_w);
        let t = bar_opacity(offset, header_h - BAR_H - 60.);
        let podcast = matches!(route, Route::Show(_) | Route::Episodes);
        let show_table = !podcast && offset >= header_h + action_height(self.main_w) - BAR_H;

        let key2 = key.clone();
        let mut page = div().relative().size_full().child(
            list(
                state,
                // gpui lays list items out at content width; force full width so the
                // header spans the panel and the flexible Title/Album columns get space.
                cx.processor(move |this, ix: usize, _window, cx| {
                    div().w_full().child(this.render_collection_item(&key2, ix, cx)).into_any_element()
                }),
            )
            .size_full(),
        );
        if show_table {
            // Spotify pins the column header under the bar on its raised #1f1f1f.
            page = page.child(
                div()
                    .absolute()
                    .top(px(BAR_H))
                    .left_0()
                    .right_0()
                    .bg(gpui::rgb(0x1f1f1f))
                    .border_b_1()
                    .border_color(theme::divider())
                    .child(table_header_row(cols, content_spacing(self.main_w))),
            );
        }
        if t > 0. {
            page = page.child(self.collection_sticky_bar(title, darken(color, HEADER_SHADE), t, route.clone(), cx));
        }
        page.into_any_element()
    }

    /// The bar that fades in once a collection's header scrolls away: Spotify
    /// fills it with the header's darker tone, a 48px play 16px in, title 8px on.
    fn collection_sticky_bar(&self, title: SharedString, color: Hsla, t: f32, route: Route, cx: &mut Context<Self>) -> AnyElement {
        let playing = self.playback.is_current_context(&route) && self.playback.playing;
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(BAR_H))
            .px_4()
            .flex()
            .items_center()
            .gap_2()
            .bg(color)
            .opacity(t)
            .child(
                big_play("collection-sticky-play", px(48.), playing)
                    .on_click(cx.listener(move |this, _, _, cx| this.play_route(&route, cx))),
            )
            .child(div().min_w_0().truncate().text_2xl().font_weight(FontWeight::BOLD).child(title))
            .into_any_element()
    }

    fn render_collection_item(&mut self, key: &str, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(Load::Ready(c)) = self.collections.get(key) else {
            return div().into_any_element();
        };
        let n = c.tracks.len();
        let cols = RowCols::for_width(c.show_album_column, self.main_w);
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
        let podcast = matches!(c.route, Route::Show(_) | Route::Episodes);
        if podcast {
            let with_show = c.route == Route::Episodes;
            return self.render_episode_row(RowSource::Collection(key.to_string()), ix - 1, &track, with_show, cx);
        }
        self.render_track_row(RowSource::Collection(key.to_string()), ix - 1, &track, cols, cx)
    }

    fn render_collection_footer(
        &mut self,
        footer: Vec<String>,
        more_by: Vec<Tile>,
        artist: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Release date 14px, copyright lines 12px, flush with the page edge (not the rows).
        let mut lines = div().flex().flex_col().text_color(theme::subdued());
        for (i, line) in footer.iter().enumerate() {
            lines = lines.child(div().text_size(if i == 0 { px(14.) } else { px(12.) }).child(line.clone()));
        }
        let more = match (more_by.is_empty(), artist) {
            (false, Some((id, name))) => {
                // Spotify's album shelf links "See discography" (not "Show all"), always.
                let disco = Route::Section(format!("disco:{id}"));
                let header = div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .child(div().text_2xl().font_weight(FontWeight::BOLD).child(format!("More by {name}")))
                    .child(
                        div()
                            .id("see-discography")
                            .cursor_pointer()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme::subdued())
                            .hover(|s| s.text_color(theme::text()).underline())
                            .child("See discography")
                            .on_click(cx.listener(move |this, _, window, cx| this.navigate(disco.clone(), window, cx))),
                    );
                let row = self.card_row_el(300, &more_by, cx);
                Some(div().flex().flex_col().gap_2().child(header).child(row).into_any_element())
            }
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .gap(px(64.))
            .px(px(content_spacing(self.main_w)))
            .pt_8()
            .pb_10()
            .child(lines)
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
        // Spotify leaves the running time off Liked Songs.
        let songs = if c.route == Route::Liked { songs_count(count) } else { songs_line(count, c.total_ms()) };
        let owner_line = c.owner_line.clone();
        let album_artist = c.album_artist.clone();
        let avatar_url = c.avatar.clone();
        let year = c.year.clone();
        let liked = route == Route::Liked;
        let show = c.show.clone();
        let save_tile = Tile {
            title: title.clone(),
            subtitle: match (&route, &album_artist) {
                (Route::Album(_), Some((_, artist))) => format!("Album • {artist}").into(),
                _ => format!("Playlist • {}", owner_line.split(" • ").next().unwrap_or("")).into(),
            },
            image: image.clone(),
            route: route.clone(),
            kind: if matches!(route, Route::Album(_)) { TileKind::Album } else { TileKind::Playlist },
        };
        let podcast = matches!(route, Route::Show(_) | Route::Episodes);
        let episodes_page = route == Route::Episodes;
        let color = if episodes_page {
            Hsla::from(gpui::rgb(0x056952))
        } else if liked {
            Hsla::from(gpui::rgb(0x5038a0))
        } else {
            header_color(self.image_color(image.as_deref(), cx))
        };
        let cover_sz = header_cover_size(self.main_w);
        // Spotify: cover radius 4, shadow 0 4px 60px rgba(0,0,0,.5).
        let shadow = vec![gpui::BoxShadow {
            color: with_alpha(gpui::black().into(), 0.5),
            offset: gpui::point(px(0.), px(4.)),
            blur_radius: px(60.),
            spread_radius: px(0.),
        }];
        let cover = if episodes_page {
            super::podcast::episodes_cover(px(cover_sz), px(4.)).shadow(shadow).into_any_element()
        } else if liked {
            super::liked_cover(px(cover_sz), px(4.)).shadow(shadow).into_any_element()
        } else {
            div()
                .rounded(px(4.))
                .shadow(shadow)
                .child(self.cover(image.as_deref(), px(cover_sz), px(4.), false, cx))
                .into_any_element()
        };
        let sp = content_spacing(self.main_w);
        let avail = (self.main_w - 2. * sp - cover_sz - sp).max(120.);
        let title_size = px(header_title_size(avail, |size| title_width(&title, size, cx)));
        let playing = self.playback.is_current_context(&route) && self.playback.playing;
        let play_route = route.clone();
        let dim = gpui::rgba(0xffffffb3);
        let dot = || div().mx_1().child("•");

        // Albums: avatar + artist link • year • N songs, X min. Others: owner • N songs, X min.
        let meta = if let Some((artist_id, artist_name)) = album_artist {
            let avatar = self.cover(avatar_url.as_deref(), px(24.), px(12.), true, cx);
            let artist_route = Route::Artist(artist_id);
            let mut rest = div().flex().text_color(dim);
            if let Some(y) = year {
                rest = rest.child(dot()).child(y);
            }
            rest = rest.child(dot()).child(songs.clone());
            div()
                .flex()
                .items_center()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_sm()
                .child(div().mr_1().flex_none().child(avatar))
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
                .child(rest)
        } else if show.is_some() {
            // A show: just the publisher, large and bold, as in Spotify.
            div().min_w_0().truncate().text_2xl().font_weight(FontWeight::BOLD).child(owner_line.clone())
        } else if episodes_page {
            div().min_w_0().truncate().text_sm().child(format!("{owner_line} • {count} episodes"))
        } else {
            // Owner in bold, then saves and the song count (all white on playlists).
            let mut parts = owner_line.split(" • ");
            let owner = parts.next().unwrap_or("").to_string();
            let mut line = div()
                .flex()
                .items_center()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_sm()
                .child(div().font_weight(FontWeight::BOLD).child(owner));
            for part in parts {
                line = line.child(dot()).child(part.to_string());
            }
            line.child(dot()).child(songs.clone())
        };
        let following_show = show.as_ref().is_some_and(|s| self.follows_show(&s.id));
        // Spotify hides "Save to Your Library" on Liked Songs and your own playlists.
        let own = matches!(route, Route::Playlist(_)) && owner_line.split(" • ").next() == Some(self.me_name().as_ref());
        let can_save = matches!(route, Route::Album(_) | Route::Playlist(_)) && !own;
        let saved = can_save && self.in_library(&route);
        let shade = darken(color, HEADER_SHADE);

        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(header_height(self.main_w)))
                    .flex()
                    .items_end()
                    .gap(px(sp))
                    .px(px(sp))
                    .pb(px(sp))
                    .bg(linear_gradient(180., linear_color_stop(color, 0.), linear_color_stop(shade, 1.)))
                    .child(cover)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().child(kind_label))
                            .child(
                                div()
                                    .text_size(title_size)
                                    .line_height(title_size * 1.2)
                                    .font_weight(FontWeight::EXTRA_BOLD)
                                    .line_clamp(2)
                                    .child(title),
                            )
                            .when(description.is_some(), |d| {
                                d.child(
                                    div()
                                        .mt_2()
                                        .text_sm()
                                        .text_color(dim)
                                        .line_clamp(2)
                                        .child(description.unwrap_or_default()),
                                )
                            })
                            .child(div().mt_2().child(meta)),
                    ),
            )
            .child(
                div()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(with_alpha(shade, 0.7), 0.),
                        linear_color_stop(theme::surface(), 1.),
                    ))
                    .child(
                        div()
                            .h(px(action_height(self.main_w)))
                            .flex()
                            .items_center()
                            .gap(px(sp))
                            .px(px(sp))
                            .child(big_play("collection-play", px(56.), playing).on_click(cx.listener(
                                move |this, _, _, cx| this.play_route(&play_route, cx),
                            )))
                            .when(!podcast, |d| {
                                d.child(
                                    action_icon("collection-shuffle", "shuffle", self.playback.shuffle)
                                        .on_click(cx.listener(|this, _, _, cx| this.toggle_shuffle(cx))),
                                )
                            })
                            .when(can_save, |d| {
                                let tile = save_tile.clone();
                                d.child(
                                    action_icon(
                                        "collection-save",
                                        if saved { "check_circle" } else { "plus_circle" },
                                        saved,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_in_library(tile.clone(), cx))),
                                )
                            })
                            .when_some(show.clone(), |d, show| {
                                d.child(
                                    super::podcast::outline_pill(
                                        "show-follow",
                                        if following_show { "Following" } else { "Follow" },
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_follow_show(show.clone(), cx))),
                                )
                            })
                            .child(action_icon("collection-more", "dots", false).on_click(cx.listener({
                                let route = route.clone();
                                move |this, ev: &gpui::ClickEvent, _, cx| {
                                    this.toggle_popup(PopupKind::Collection(route.clone()), ev.position(), cx)
                                }
                            }))),
                    )
                    .when_else(
                        podcast,
                        |d| {
                            d.child(
                                div()
                                    .px_6()
                                    .pb_2()
                                    .text_2xl()
                                    .font_weight(FontWeight::BOLD)
                                    .child(if episodes_page { "" } else { "All Episodes" }),
                            )
                        },
                        |d| d.child(table_header_pad(cols, sp)),
                    ),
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
        let added = track.added_at.as_deref().map(|d| fmt_added(d, chrono::Utc::now())).unwrap_or_default();
        let artists = track.artists.clone();
        let id_prefix: SharedString = match &source {
            RowSource::Collection(k) => format!("row-{k}").into(),
            RowSource::ArtistTop(id) => format!("top-{id}").into(),
            RowSource::Search | RowSource::SearchEpisodes => "search-row".into(),
        };
        let plays = match &source {
            RowSource::ArtistTop(aid) => match self.artists.get(aid) {
                Some(Load::Ready(p)) => p.info.as_ref().and_then(|i| i.playcounts.get(&track.uri)).map(|n| fmt_count(*n)),
                _ => None,
            },
            _ => None,
        };
        // Collection pages follow Spotify's fluid page padding; search and the
        // artist page keep their own 24px.
        let row_margin = match &source {
            RowSource::Collection(_) => content_spacing(self.main_w),
            _ => 24.,
        };
        let src_dbl = source.clone();
        let src_btn = source.clone();
        let track_id = track.id.clone();
        let menu_track = track.clone();

        let hkey: SharedString = format!("{id_prefix}-{ix}").into();
        let ht = self.hover_t(&hkey);
        // Secondary text turns white while the row is hovered, as in Spotify. Text
        // colour is fixed at layout, so this follows the hover state, not group_hover.
        let secondary = if ht > 0.5 { theme::text() } else { theme::subdued() };
        let mut artist_line = div().truncate().text_sm().text_color(secondary).flex().gap_0();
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
            .on_hover(self.on_hover_fade(hkey, cx))
            .group("track-row")
            .h(px(56.))
            .mx(px(row_margin))
            .px_4()
            .flex()
            .items_center()
            .gap_4()
            .rounded(px(4.))
            .bg(super::fade(theme::row_hover(), ht))
            .child(
                div()
                    .w(px(INDEX_W))
                    .flex_none()
                    .flex()
                    .justify_center()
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
                            .child(icon(if playing { "pause" } else { "play" }, px(16.), theme::text()))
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
                grow(div(), 4.)
                    .flex_basis(px(0.))
                    .flex_shrink()
                    .min_w(px(120.))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap_3()
                    .when(true, |d| match cover {
                        Some(c) => d.child(c),
                        None => d,
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .w_full()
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
                                                .size(px(16.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                // Spotify's current badge: 16px, faint white fill, white "E".
                                                .rounded(px(4.))
                                                .bg(gpui::rgba(0xffffff1a))
                                                .text_color(theme::text())
                                                .text_size(px(12.))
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
                    grow(div(), 2.)
                        .id((SharedString::from(format!("{id_prefix}-album")), ix))
                        .flex_basis(px(0.))
                        .min_w(px(120.))
                        .truncate()
                        .text_sm()
                        .text_color(secondary)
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
                    grow(div(), 2.)
                        .flex_basis(px(0.))
                        .min_w(px(120.))
                        .truncate()
                        .text_sm()
                        .text_color(theme::subdued())
                        .child(added.clone()),
                )
            })
            .when_some(plays, |d, plays| {
                d.child(
                    div()
                        .w(px(160.))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .text_sm()
                        .text_color(theme::subdued())
                        .child(plays),
                )
            })
            // Spotify's last column: [add/liked 16] 12 [duration] 12 [more 16], min 120px.
            .child(
                grow(div(), 1.)
                    .flex_basis(px(0.))
                    .min_w(px(LAST_MIN_W))
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        div()
                            .id((SharedString::from(format!("{id_prefix}-like")), ix))
                            .flex_none()
                            .mr(px(12.))
                            .opacity(if liked { 1. } else { 0. })
                            .group_hover("track-row", |s| s.opacity(1.))
                            .cursor_pointer()
                            .child(icon(
                                if liked { "check_circle" } else { "plus_circle" },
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
                            .flex_none()
                            .min_w(px(40.))
                            .text_right()
                            .text_sm()
                            .text_color(theme::subdued())
                            .child(fmt_ms(track.duration_ms)),
                    )
                    .child(
                        div()
                            .id((SharedString::from(format!("{id_prefix}-more")), ix))
                            .flex_none()
                            .ml(px(12.))
                            .opacity(0.)
                            .group_hover("track-row", |s| s.opacity(1.))
                            .cursor_pointer()
                            .child(icon("dots", px(DOTS_W), theme::text()))
                            .on_click({
                                let t = track.clone();
                                cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.open_menu(t.clone(), ev.position(), cx)
                                })
                            }),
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
            RowSource::SearchEpisodes => match &self.search {
                Some(Load::Ready(r)) => (r.episodes.clone(), None),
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
        let (artist, top, albums, related, info) = match self.artists.get(id) {
            Some(Load::Ready(p)) => (p.artist.clone(), p.top.clone(), p.albums.clone(), p.related.clone(), p.info.clone()),
            Some(Load::Failed(e)) => return centered_message("Couldn't load this artist", Some(e.clone())),
            _ => return skeleton::artist_page(),
        };
        let (scroll, expanded, filter) = {
            let ui = self.artist_ui.entry(id.to_string()).or_default();
            (ui.scroll.clone(), ui.expanded, ui.filter)
        };
        let image = pick_image(&artist.images, 640);
        let header = info.as_ref().and_then(|i| i.header_image.clone()).or(image.clone());
        let color = header_color(self.image_color(header.as_deref(), cx));
        let banner_image = self.image(header.as_deref(), self.main_w, cx);
        // Spotify's app shows monthly listeners under the name; followers
        // only when that isn't known.
        let audience = match &info {
            Some(i) if i.monthly_listeners > 0 => format!("{} monthly listeners", fmt_count(i.monthly_listeners)),
            _ => String::new(),
        };
        let verified = info.as_ref().map(|i| i.verified).unwrap_or(true);
        let route = Route::Artist(id.to_string());
        let playing = self.playback.is_current_context(&route) && self.playback.playing;
        let followers = artist.followers.as_ref().and_then(|f| f.total).unwrap_or(0);
        let cols = RowCols { cover: true, album: false, added: false };

        let offset = -f32::from(scroll.offset().y);
        let t = bar_opacity(offset, BANNER_H - BAR_H - 60.);

        // Banner: full-bleed artist image, dark gradient, name bottom-left.
        let name_chars = artist.name.chars().count().max(1) as f32;
        let name_size = px(((self.main_w - 48.) / (name_chars * 0.62)).clamp(36., 96.));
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
                    .when(verified, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(verified_badge(24.))
                                .child("Verified Artist"),
                        )
                    })
                    .child(
                        div()
                            .text_size(name_size)
                            .line_height(name_size * 1.05)
                            .font_weight(FontWeight::BLACK)
                            .line_clamp(1)
                            .child(artist.name.clone()),
                    )
                    .child(div().text_base().child(if audience.is_empty() {
                        if followers > 0 { format!("{} followers", fmt_count(followers as u64)) } else { String::new() }
                    } else {
                        audience.clone()
                    })),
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
        let popular_releases = info.as_ref().map(|i| i.popular.clone()).filter(|p| !p.is_empty());
        let disco_source = match (&popular_releases, filter) {
            (Some(p), DiscoFilter::Popular) => p.clone(),
            _ => albums.clone(),
        };
        let newest = albums.iter().filter_map(|a| a.release_date.clone()).max();
        let tiles: Vec<Tile> = disco_source
            .iter()
            .filter(|a| match filter {
                DiscoFilter::Popular => true,
                DiscoFilter::Albums => kind_of(a) == "album",
                DiscoFilter::Singles => kind_of(a) == "single",
                DiscoFilter::Compilations => kind_of(a) == "compilation",
            })
            .enumerate()
            .map(|(i, a)| {
                let latest = filter == DiscoFilter::Popular && i == 0 && a.release_date.is_some() && a.release_date == newest;
                disco_tile(a, latest)
            })
            .collect();
        let has_compilations = albums.iter().any(|a| kind_of(a) == "compilation");
        let chips = div().flex().gap_2().children([
            (DiscoFilter::Popular, "Popular releases", "disco-chip-popular"),
            (DiscoFilter::Albums, "Albums", "disco-chip-albums"),
            (DiscoFilter::Singles, "Singles and EPs", "disco-chip-singles"),
            (DiscoFilter::Compilations, "Compilations", "disco-chip-compilations"),
        ].into_iter().filter(|(f, ..)| *f != DiscoFilter::Compilations || has_compilations).map(|(f, label, cid)| {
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

        let on_tour = info.as_ref().filter(|i| !i.concerts.is_empty()).map(|i| render_on_tour(id, i));
        let about = info.clone().map(|i| self.render_artist_about(&artist, &i, cx));
        let pick = info.as_ref().and_then(|i| i.pick.clone()).map(|p| self.render_artist_pick(&p, image.as_deref(), cx));
        let mut shelf = |this: &mut Self, ix: usize, title: String, tiles: Vec<Tile>| {
            (!tiles.is_empty()).then(|| this.render_card_row(ix, &title, &tiles, None, cx))
        };
        let featuring = info.as_ref().map(|i| i.featuring.iter().map(Tile::mix).collect()).unwrap_or_default();
        let featuring = shelf(self, 61, format!("Featuring {}", artist.name), featuring);
        let discovered = info.as_ref().map(|i| i.discovered_on.iter().map(Tile::mix).collect()).unwrap_or_default();
        let discovered = shelf(self, 62, "Discovered on".into(), discovered);
        let own_lists = info.as_ref().map(|i| i.playlists.iter().map(Tile::mix).collect()).unwrap_or_default();
        let own_lists = shelf(self, 63, "Artist Playlists".into(), own_lists);
        let appears = info.as_ref().map(|i| i.appears_on.iter().map(|a| disco_tile(a, false)).collect()).unwrap_or_default();
        let appears = shelf(self, 64, "Appears On".into(), appears);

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
                    .child({
                        let following = self.artist_following(id, cx);
                        let fid = id.to_string();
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
                            .when(following.is_none(), |d| d.opacity(0.))
                            .child(if following == Some(true) { "Following" } else { "Follow" })
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_follow(fid.clone(), cx)))
                    })
                    .child(
                        icon_button("artist-more", "dots", px(28.), false).on_click(cx.listener({
                            let route = route.clone();
                            move |this, ev: &gpui::ClickEvent, _, cx| {
                                this.toggle_popup(PopupKind::Collection(route.clone()), ev.position(), cx)
                            }
                        })),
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
                    .children(pick)
                    .children(discography)
                    .children(featuring)
                    .children(on_tour)
                    .children(about)
                    .children(discovered)
                    .children(own_lists)
                    .children(fans)
                    .children(appears),
            );

        let mut page = div().relative().size_full().child(content);
        if t > 0. {
            page = page.child(self.sticky_bar("artist-sticky-play", artist.name.clone().into(), color, t, route, cx));
        }
        page.into_any_element()
    }
}

impl Root {
    /// Load a Browse category page once.
    fn ensure_browse_page(&mut self, uri: &str, cx: &mut Context<Self>) {
        if self.browse_pages.contains_key(uri) {
            return;
        }
        self.browse_pages.insert(uri.to_string(), Load::Loading);
        let social = self.social.clone();
        let key = uri.to_string();
        cx.spawn(async move |this, cx| {
            let res = crate::rt::run({
                let key = key.clone();
                async move { crate::pathfinder::browse_page(&social, &key).await }
            })
            .await;
            this.update(cx, |this, cx| {
                let page = match res {
                    Ok(p) => Load::Ready(p),
                    Err(e) => Load::Failed(format!("{e:#}")),
                };
                this.browse_pages.insert(key, page);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A Browse category (Pop, Podcasts, ...): its colour, title and shelves.
    fn render_browse_page(&mut self, uri: &str, cx: &mut Context<Self>) -> AnyElement {
        self.ensure_browse_page(uri, cx);
        let page = match self.browse_pages.get(uri) {
            Some(Load::Ready(p)) => p.clone(),
            Some(Load::Failed(e)) => return centered_message("Couldn't load this page", Some(e.clone())),
            _ => return skeleton::card_rows(3),
        };
        let color = page.color.map(super::search::rgb_hex).unwrap_or_else(|| header_color(None));
        let title_size = px(((self.main_w - 48.) / (page.title.chars().count().max(1) as f32 * 0.62)).clamp(36., 96.));
        let mut shelves = div().flex().flex_col().gap_8().px_6().pt_6().pb_10();
        for (i, shelf) in page.shelves.iter().enumerate() {
            let tiles: Vec<Tile> = shelf.cards.iter().filter_map(Tile::from_card).collect();
            if tiles.is_empty() {
                continue;
            }
            if tiles.iter().all(|t| t.kind == TileKind::Page) {
                // Sub-categories: coloured tiles like Browse all.
                let mut grid = div().flex().flex_wrap().gap_4();
                for (j, card) in shelf.cards.iter().enumerate() {
                    if let crate::pathfinder::Card::Page(t) = card {
                        let cat = super::search::Category {
                            name: t.title.clone().into(),
                            color: t.color.map(super::search::rgb_hex).unwrap_or_else(|| super::search::category_color(&t.title)),
                            image: t.image.clone(),
                            uri: Some(t.uri.clone()),
                        };
                        grid = grid.child(self.render_category_tile(1000 + i * 100 + j, &cat, cx));
                    }
                }
                for _ in 0..8 {
                    grid = grid.child(div().h(px(0.)).flex_grow().flex_basis(px(180.)).min_w(px(180.)));
                }
                shelves = shelves.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(div().text_2xl().font_weight(FontWeight::BOLD).child(shelf.title.clone()))
                        .child(grid),
                );
            } else {
                shelves = shelves.child(self.render_card_row(700 + i, &shelf.title, &tiles, None, cx));
            }
        }
        div()
            .id(SharedString::from(format!("browse-page-{uri}")))
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .h(px(240.))
                    .flex()
                    .items_end()
                    .px_6()
                    .pb_6()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(color, 0.),
                        linear_color_stop(darken(color, 0.5), 1.),
                    ))
                    .child(
                        div()
                            .text_size(title_size)
                            .line_height(title_size * 1.05)
                            .font_weight(FontWeight::BLACK)
                            .line_clamp(1)
                            .child(page.title.clone()),
                    ),
            )
            .child(
                div()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(with_alpha(darken(color, 0.5), 0.5), 0.),
                        linear_color_stop(theme::surface(), 1.),
                    ))
                    .child(shelves),
            )
            .into_any_element()
    }
}

/// A discography card: "2020 • Album", or "Latest Release • Single".
fn disco_tile(a: &crate::api::Album, latest: bool) -> Tile {
    let kind = match a.album_type.as_deref().unwrap_or("album") {
        "single" if a.total_tracks.unwrap_or(1) > 3 => "EP",
        "single" => "Single",
        "compilation" => "Compilation",
        _ => "Album",
    };
    let year = a.release_date.as_deref().map(|d| d.get(..4).unwrap_or(d)).unwrap_or("");
    let when = if latest { "Latest Release" } else { year };
    Tile { subtitle: format!("{when} • {kind}").trim_start_matches(" • ").to_string().into(), ..Tile::album(a) }
}

/// Day of the week for a civil date (0 = Sunday).
fn weekday(y: i32, m: u32, d: u32) -> usize {
    let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    ((y + y / 4 - y / 100 + y / 400 + t[(m as usize - 1) % 12] + d as i32).rem_euclid(7)) as usize
}

/// "Sat 7:30 PM": the concert's local start, as Spotify prints it.
fn concert_when(date: &str, time: &str) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let mut p = date.split('-').map(|x| x.parse::<i32>().unwrap_or(0));
    let (y, m, d) = (p.next().unwrap_or(0), p.next().unwrap_or(0), p.next().unwrap_or(0));
    if !(1..=12).contains(&m) || d < 1 {
        return String::new();
    }
    let day = DAYS[weekday(y, m as u32, d as u32)];
    let Some((h, min)) = time.split_once(':').and_then(|(h, mm)| Some((h.parse::<u32>().ok()?, mm))) else {
        return day.to_string();
    };
    let (h12, ampm) = match h { 0 => (12, "AM"), 1..=11 => (h, "AM"), 12 => (12, "PM"), _ => (h - 12, "PM") };
    format!("{day} {h12}:{min} {ampm}")
}

/// "On Tour": up to nine concerts in a three-column grid, a 64px date block
/// on each, and Spotify's "View all upcoming concerts (N)" link.
fn render_on_tour(artist_id: &str, info: &crate::pathfinder::ArtistOverview) -> AnyElement {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut grid = div().grid().grid_cols(3).gap_x(px(16.)).gap_y(px(24.));
    for c in info.concerts.iter().take(9) {
        let mut parts = c.date.split('-');
        let (_y, m, d) = (parts.next(), parts.next(), parts.next());
        let month = m.and_then(|m| m.parse::<usize>().ok()).and_then(|m| MONTHS.get(m.wrapping_sub(1))).copied().unwrap_or("");
        let day = d.and_then(|d| d.parse::<u32>().ok()).map(|d| d.to_string()).unwrap_or_default();
        let when = concert_when(&c.date, &c.time);
        let line = [when, c.venue.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" • ");
        grid = grid.child(
            div()
                .flex()
                .gap_4()
                .min_w_0()
                .child(
                    div()
                        .size(px(64.))
                        .flex_none()
                        .rounded(px(4.))
                        .bg(with_alpha(gpui::white(), 0.1))
                        .px(px(8.))
                        .pt(px(5.))
                        .flex()
                        .flex_col()
                        .child(div().text_sm().font_weight(FontWeight::BOLD).child(month))
                        .child(div().text_2xl().line_height(px(30.)).font_weight(FontWeight::BOLD).child(day)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(div().truncate().text_base().font_weight(FontWeight::BOLD).child(c.city.clone()))
                        .child(div().truncate().text_sm().text_color(theme::subdued()).child(if c.festival {
                            format!("{} (festival)", c.title)
                        } else {
                            c.title.clone()
                        }))
                        .child(div().truncate().text_sm().text_color(theme::subdued()).child(line)),
                ),
        );
    }
    let url = format!("https://open.spotify.com/artist/{artist_id}/concerts");
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .child(div().text_2xl().font_weight(FontWeight::BOLD).child("On Tour"))
                .child(
                    div()
                        .id("all-concerts")
                        .cursor_pointer()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::subdued())
                        .hover(|s| s.text_color(theme::text()).underline())
                        .child(format!("View all upcoming concerts ({})", info.concert_count.max(info.concerts.len())))
                        .on_click(move |_, _, _| { open::that_in_background(url.as_str()); }),
                ),
        )
        .child(grid)
        .into_any_element()
}

impl Root {
    /// "Artist pick": the pinned item on its background photo, the artist's
    /// comment in a white pill, and the item's cover, title and type.
    fn render_artist_pick(&mut self, pick: &crate::pathfinder::ArtistPick, avatar: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let bg = self.image(pick.background.as_deref().or(pick.thumbnail.as_deref()), 343., cx);
        let thumb = self.image(pick.thumbnail.as_deref().or(pick.background.as_deref()), 76., cx);
        let face = self.image(avatar, 24., cx);
        let route = super::social::route_for(&pick.uri);
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_2xl().font_weight(FontWeight::BOLD).child("Artist pick"))
            .child(
                div()
                    .id("artist-pick")
                    .relative()
                    .w(px(343.))
                    .h(px(250.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(theme::tile())
                    .cursor_pointer()
                    .when_some(bg, |d, image| d.child(img(image).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Cover)))
                    .child(div().absolute().top_0().left_0().size_full().bg(linear_gradient(
                        180.,
                        linear_color_stop(with_alpha(gpui::black(), 0.), 0.3),
                        linear_color_stop(with_alpha(gpui::black(), 0.7), 1.),
                    )))
                    .when(!pick.comment.is_empty(), |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(15.))
                                .left(px(15.))
                                .max_w(px(313.))
                                .h(px(28.))
                                .pl(px(2.))
                                .pr(px(8.))
                                .rounded(px(100.))
                                .bg(gpui::white())
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(match face {
                                    Some(image) => img(image).size(px(24.)).rounded_full().flex_none().into_any_element(),
                                    None => div().size(px(24.)).rounded_full().bg(theme::tile()).into_any_element(),
                                })
                                .child(div().truncate().text_sm().text_color(gpui::black()).child(pick.comment.clone())),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .left(px(16.))
                            .top(px(158.))
                            .right(px(16.))
                            .flex()
                            .gap(px(20.))
                            .child(match thumb {
                                Some(image) => img(image).size(px(76.)).rounded(px(4.)).flex_none().object_fit(ObjectFit::Cover).into_any_element(),
                                None => div().size(px(76.)).rounded(px(4.)).bg(theme::tile()).into_any_element(),
                            })
                            .child(
                                div()
                                    .pt(px(7.))
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(div().text_base().line_height(px(22.)).font_weight(FontWeight::BOLD).line_clamp(2).child(pick.title.clone()))
                                    .child(div().text_sm().text_color(theme::subdued()).child(pick.subtitle.clone())),
                            ),
                    )
                    .when_some(route, |d, route| d.on_click(cx.listener(move |this, _, window, cx| this.navigate(route.clone(), window, cx)))),
            )
            .into_any_element()
    }

    /// "About": the artist's gallery photo filling a 516pt card, darkened
    /// toward the bottom, with monthly listeners and three lines of bio.
    fn render_artist_about(
        &mut self,
        artist: &crate::api::Artist,
        info: &crate::pathfinder::ArtistOverview,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let photo = info.gallery_image.clone().or_else(|| pick_image(&artist.images, 1000));
        let width = (self.main_w - 48.).max(320.);
        let picture = self.image(photo.as_deref(), width, cx);
        // One paragraph, like Spotify's card: tags out, whitespace collapsed.
        let bio = crate::app::strip_html(&info.bio).split_whitespace().collect::<Vec<_>>().join(" ");
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_2xl().font_weight(FontWeight::BOLD).child("About"))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(516.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(gpui::rgb(0x282828))
                    .when_some(picture, |d, image| d.child(img(image).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Cover)))
                    .child(div().absolute().top_0().left_0().size_full().bg(linear_gradient(
                        180.,
                        linear_color_stop(with_alpha(gpui::black(), 0.), 0.),
                        linear_color_stop(with_alpha(gpui::black(), 0.7), 1.),
                    )))
                    .child(
                        div()
                            .absolute()
                            .left(px(40.))
                            .bottom(px(40.))
                            .max_w(px(592.))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .when(info.monthly_listeners > 0, |d| {
                                d.child(
                                    div()
                                        .text_base()
                                        .font_weight(FontWeight::BOLD)
                                        .child(format!("{} monthly listeners", fmt_count(info.monthly_listeners))),
                                )
                            })
                            .when(!bio.is_empty(), |d| d.child(div().text_base().line_height(px(24.)).line_clamp(3).child(bio))),
                    ),
            )
            .into_any_element()
    }
}

/// Track table header (Spotify: 36px, 14px gray labels, 1px divider, 14px gap
/// before the first row). Columns line up with `render_track_row`.
pub(super) fn table_header(cols: RowCols) -> AnyElement {
    table_header_pad(cols, 24.)
}

/// `table_header` with the rows' side margin.
fn table_header_pad(cols: RowCols, margin: f32) -> AnyElement {
    div()
        .mb(px(14.))
        .child(div().mx(px(margin)).border_b_1().border_color(theme::divider()).child(table_header_row(cols, 0.)))
        .into_any_element()
}

/// The bare header row, also pinned under the sticky bar.
fn table_header_row(cols: RowCols, margin: f32) -> AnyElement {
    div()
        .h(px(36.))
        .mx(px(margin))
        .px_4()
        .flex()
        .items_center()
        .gap_4()
        .text_sm()
        .text_color(theme::subdued())
        .child(div().w(px(INDEX_W)).flex_none().flex().justify_center().text_base().child("#"))
        .child(grow(div(), 4.).flex_basis(px(0.)).min_w(px(120.)).child("Title"))
        .when(cols.album, |d| d.child(grow(div(), 2.).flex_basis(px(0.)).min_w(px(120.)).child("Album")))
        .when(cols.added, |d| d.child(grow(div(), 2.).flex_basis(px(0.)).min_w(px(120.)).child("Date added")))
        .child(
            grow(div(), 1.)
                .flex_basis(px(0.))
                .min_w(px(LAST_MIN_W))
                .flex()
                .justify_end()
                // The clock sits over the duration: past the 16px "more" slot and its 12px gap.
                // A child margin, not padding: padding would count toward the flex basis
                // and widen this column past the rows' one.
                .child(div().mr(px(DOTS_W + 12. + 4.)).child(icon("clock", px(16.), theme::subdued()))),
        )
        .into_any_element()
}

/// Spotify's 32px action-bar icons: gray, white on hover, green when on.
fn action_icon(id: &'static str, name: &str, active: bool) -> Stateful<Div> {
    let color = if active { theme::green() } else { theme::subdued() };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(32.))
        .cursor_pointer()
        .child(
            gpui::svg()
                .path(SharedString::from(format!("icons/{name}.svg")))
                .size(px(32.))
                .text_color(color)
                .hover(|s| s.text_color(if active { theme::green_hover() } else { theme::text() })),
        )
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
        // 176 + 4 per extra card; the row is 24px wider than content width.
        assert_eq!(cards_that_fit(100.), 1);
        // 8 cards need 8*176 + 7*4 = 1436 -> main_w = 1436 + 48 - 24
        assert_eq!(cards_that_fit(1460.), 8);
        assert_eq!(cards_that_fit(1459.), 7);
        let (n, w) = card_grid(748.);
        assert_eq!(n, 4);
        assert!(w >= 176.);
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
    fn fluid_spacing_and_header() {
        assert_eq!(content_spacing(500.), 16.);
        assert!((content_spacing(742.) - 18.68).abs() < 0.01);
        assert_eq!(content_spacing(1200.), 24.);
        assert!((header_height(742.) - 236.2).abs() < 0.1);
        assert_eq!(header_height(916.), 270.);
        assert_eq!(header_height(400.), 216.);
        assert_eq!(header_height(1400.), 276.);
        assert!((action_height(916.) - 99.92).abs() < 0.01);
    }

    #[test]
    fn header_cover_scales_with_panel() {
        assert_eq!(header_cover_size(500.), 128.);
        assert!((header_cover_size(916.) - 205.5).abs() < 0.1);
        assert_eq!(header_cover_size(1024.), 232.);
        assert_eq!(header_cover_size(1600.), 232.);
    }

    #[test]
    fn header_title_picks_largest_fit() {
        let w = |chars: f32| move |size: f32| chars * size * 0.55;
        assert_eq!(header_title_size(868., w(16.)), 96.);
        assert_eq!(header_title_size(641., w(16.)), 72.);
        assert_eq!(header_title_size(515., w(16.)), 48.);
        assert_eq!(header_title_size(515., w(60.)), 32.);
    }

    #[test]
    fn date_added_relative_then_absolute() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-04T12:00:00Z").unwrap().with_timezone(&chrono::Utc);
        assert_eq!(fmt_added("2026-12-04T11:59:30Z", now), "30 seconds ago");
        assert_eq!(fmt_added("2026-12-04T11:00:00Z", now), "1 hour ago");
        assert_eq!(fmt_added("2026-12-01T12:00:00Z", now), "3 days ago");
        assert_eq!(fmt_added("2026-11-06T12:00:00Z", now), "4 weeks ago");
        assert_eq!(fmt_added("2026-10-01T12:00:00Z", now), "Oct 1, 2026");
        assert_eq!(fmt_added("2020-04-10", now), "Apr 10, 2020");
    }

    #[test]
    fn songs_pluralise() {
        assert!(songs_line(1, 61_000).starts_with("1 song,"));
        assert!(songs_line(12, 3_600_000).starts_with("12 songs, 1 hr"));
        assert_eq!(songs_count(3106), "3,106 songs");
        assert_eq!(songs_count(1_234_567), "1,234,567 songs");
        assert_eq!(songs_count(999), "999 songs");
    }
}
