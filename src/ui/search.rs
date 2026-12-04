//! The Search page: "Browse all" category grid, filter chips and results.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, hsla, px,
};

use super::pages::{RowCols, RowSource, centered_message, chip, table_header};
use super::text_input::{TextInput, TextInputEvent};
use super::When;
use crate::api::{BrowseCategory, pick_image};
use crate::app::{Load, Root, Route, Tile};
use crate::rt;
use crate::theme;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SearchFilter {
    All,
    Songs,
    Artists,
    Albums,
    Playlists,
    Podcasts,
    Audiobooks,
    Genres,
}

impl SearchFilter {
    /// The order used when Spotify doesn't send one.
    const DEFAULT_ORDER: [SearchFilter; 8] = [
        SearchFilter::All,
        SearchFilter::Artists,
        SearchFilter::Songs,
        SearchFilter::Playlists,
        SearchFilter::Albums,
        SearchFilter::Podcasts,
        SearchFilter::Audiobooks,
        SearchFilter::Genres,
    ];

    /// Spotify's wording.
    pub fn label(self) -> &'static str {
        match self {
            SearchFilter::All => "All",
            SearchFilter::Songs => "Songs",
            SearchFilter::Artists => "Artists",
            SearchFilter::Albums => "Albums",
            SearchFilter::Playlists => "Playlists",
            SearchFilter::Podcasts => "Podcasts & Shows",
            SearchFilter::Audiobooks => "Audiobooks",
            SearchFilter::Genres => "Genres & Moods",
        }
    }
}

/// The chips for a result set, in Spotify's order for the query: All, then
/// its `chipOrder` (TRACKS, ARTISTS, ...; it puts Artists first for a band's
/// name), then any chip it left out in the default order. Spotify's single
/// "Podcasts & Shows" chip covers PODCASTS and EPISODES (shows, then
/// episodes, on one tab). Audiobooks and Genres only come from the private
/// API, so their chips hide when empty.
pub fn chip_order(order: &[String], results: &crate::api::SearchResults) -> Vec<SearchFilter> {
    let mut out = vec![SearchFilter::All];
    let push = |f: SearchFilter, out: &mut Vec<SearchFilter>| {
        if !out.contains(&f) {
            out.push(f);
        }
    };
    for name in order {
        match name.as_str() {
            "TRACKS" => push(SearchFilter::Songs, &mut out),
            "ARTISTS" => push(SearchFilter::Artists, &mut out),
            "ALBUMS" => push(SearchFilter::Albums, &mut out),
            "PLAYLISTS" => push(SearchFilter::Playlists, &mut out),
            "PODCASTS" | "EPISODES" => push(SearchFilter::Podcasts, &mut out),
            "AUDIOBOOKS" => push(SearchFilter::Audiobooks, &mut out),
            "GENRES" => push(SearchFilter::Genres, &mut out),
            // VIDEOS, USERS, ...: no chip in Riff.
            _ => {}
        }
    }
    for f in SearchFilter::DEFAULT_ORDER {
        push(f, &mut out);
    }
    out.retain(|f| match f {
        SearchFilter::Audiobooks => !results.audiobooks.is_empty(),
        SearchFilter::Genres => !results.genres.is_empty(),
        _ => true,
    });
    out
}

#[derive(Clone)]
pub struct Category {
    pub name: SharedString,
    pub color: Hsla,
    pub image: Option<String>,
    /// The category's browse page (`spotify:page:...`). Without one, a click
    /// searches for the name.
    pub uri: Option<String>,
}

/// `0xRRGGBB` as a colour.
pub fn rgb_hex(c: u32) -> Hsla {
    gpui::Rgba {
        r: ((c >> 16) & 0xff) as f32 / 255.,
        g: ((c >> 8) & 0xff) as f32 / 255.,
        b: (c & 0xff) as f32 / 255.,
        a: 1.,
    }
    .into()
}

pub(super) fn categories_from_pathfinder(tiles: Vec<crate::pathfinder::BrowseTile>) -> Vec<Category> {
    tiles
        .into_iter()
        .map(|t| Category {
            color: t.color.map(rgb_hex).unwrap_or_else(|| category_color(&t.title)),
            image: t.image,
            uri: Some(t.uri),
            name: t.title.into(),
        })
        .collect()
}

/// Search-page state hung off `Root`.
pub struct SearchUi {
    pub input: Entity<TextInput>,
    pub filter: SearchFilter,
    pub categories: Option<Load<Vec<Category>>>,
}

impl SearchUi {
    pub fn new(cx: &mut Context<Root>) -> Self {
        SearchUi {
            input: cx.new(|cx| TextInput::new("What do you want to play?", cx)),
            filter: SearchFilter::All,
            categories: None,
        }
    }
}

/// Browse tiles: columns at least 254 wide (each with 12px padding either
/// side) across the content width plus 24, as on Spotify. Returns
/// (columns, tile width); tiles sit 24 apart.
pub fn tile_grid(main_w: f32) -> (usize, f32) {
    let row = main_w - 48. + 24.;
    let n = ((row / 254.).floor() as i64).max(1) as usize;
    (n, ((row / n as f32 - 24.) * 100.).floor() / 100.)
}

/// Height of a Browse tile `w` wide (Spotify's 0.5618 aspect).
pub fn tile_height(w: f32) -> f32 {
    (w * 0.5618).round()
}

/// The All tab's top row: Spotify's results grid has as many 180px columns
/// (12px gaps) as fit; the top result spans two of them, the songs the rest.
/// Returns the top result card's width.
pub fn top_result_width(main_w: f32) -> f32 {
    let content = main_w - 48.;
    let n = (((content + 12.) / 192.).floor() as i64).max(4) as f32;
    let col = (content - 12. * (n - 1.)) / n;
    2. * col + 12.
}

/// Used when `/browse/categories` is unavailable.
const FALLBACK_GENRES: &[&str] = &[
    "Pop", "Hip-Hop", "Rock", "Latin", "Dance/Electronic", "Indie", "Workout", "Mood", "Chill",
    "R&B", "Country", "Jazz", "Classical", "Metal", "Folk & Acoustic", "Soul", "Blues", "Punk",
    "Reggae", "K-pop", "Ambient", "Focus", "Sleep", "Party", "Gaming", "Wellness",
];

/// Stable, saturated tile colour derived from the name.
pub fn category_color(name: &str) -> Hsla {
    // FNV-1a
    let mut h: u32 = 0x811c9dc5;
    for b in name.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x01000193);
    }
    let hue = (h % 360) as f32 / 360.0;
    let sat = 0.55 + ((h >> 9) % 30) as f32 / 100.0;
    let light = 0.34 + ((h >> 17) % 10) as f32 / 100.0;
    hsla(hue, sat, light, 1.0)
}

pub fn fallback_categories() -> Vec<Category> {
    FALLBACK_GENRES
        .iter()
        .map(|n| Category { name: (*n).into(), color: category_color(n), image: None, uri: None })
        .collect()
}

fn categories_from_api(items: Vec<BrowseCategory>) -> Vec<Category> {
    items
        .into_iter()
        .map(|c| Category {
            color: category_color(&c.name),
            image: pick_image(&c.icons, 128),
            name: c.name.into(),
            uri: None,
        })
        .collect()
}

impl Root {
    pub fn wire_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.search_ui.input.clone();
        self.search_focus = input.focus_handle(cx);
        cx.subscribe_in(&input, window, |this, _, ev: &TextInputEvent, window, cx| match ev {
            // Spotify: typing searches as you go; deleting everything goes
            // back to Browse all.
            TextInputEvent::Change(text) => this.search_typed(text.clone(), window, cx),
            // Spotify: Escape empties the field but keeps the results (and the
            // focus), like the clear button.
            TextInputEvent::Escape => this.clear_search_field(cx),
            // Spotify: Enter leaves the field, keeping the text.
            TextInputEvent::Submit => {
                window.focus(&this.root_focus);
                cx.notify();
            }
        })
        .detach();
    }

    /// Open a search page for `q` from code: category tiles, Browse ("").
    pub fn run_search(&mut self, q: &str, window: &mut Window, cx: &mut Context<Self>) {
        if *self.route() == Route::Search(q.to_string()) {
            self.sync_search_field(q, cx);
            window.focus(&self.search_focus);
        } else {
            self.navigate(Route::Search(q.to_string()), window, cx);
        }
    }

    fn sync_search_field(&mut self, q: &str, cx: &mut Context<Self>) {
        self.search_ui.input.update(cx, |i, cx| i.set_text(q, cx));
        if self.search_query != q {
            self.set_search_query(q.to_string(), cx);
        }
    }

    /// The clear button and Escape: empty the field only. The results for
    /// the last query stay on screen until something new is typed.
    pub fn clear_search_field(&mut self, cx: &mut Context<Self>) {
        self.search_ui.input.update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
    }

    fn ensure_categories(&mut self, cx: &mut Context<Self>) {
        if self.search_ui.categories.is_some() {
            return;
        }
        self.search_ui.categories = Some(Load::Loading);
        let api = self.api.clone();
        let social = self.social.clone();
        cx.spawn(async move |this, cx| {
            let res = rt::run(async move {
                match crate::pathfinder::browse_all(&social).await {
                    Ok(tiles) if !tiles.is_empty() => return Ok(categories_from_pathfinder(tiles)),
                    Ok(_) => log::warn!("browse via pathfinder: no tiles"),
                    Err(e) => log::warn!("browse via pathfinder: {e:#}"),
                }
                api.browse_categories().await.map(categories_from_api)
            })
            .await;
            this.update(cx, |this, cx| {
                let cats = match res {
                    Ok(items) if !items.is_empty() => items,
                    other => {
                        if let Err(e) = other {
                            log::info!("browse categories unavailable, using fallback: {e:#}");
                        }
                        fallback_categories()
                    }
                };
                this.search_ui.categories = Some(Load::Ready(cats));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_search(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.search_query.trim().is_empty() {
            return self.render_browse_all(cx);
        }
        let chips = self.render_search_chips(cx);
        let body = self.render_search_body(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(chips)
            .child(div().id("search-scroll").flex_1().min_h_0().overflow_y_scroll().child(body))
            .into_any_element()
    }

    fn render_search_chips(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.search_ui.filter;
        let chips = match &self.search {
            Some(Load::Ready(r)) => chip_order(&r.chip_order, r),
            _ => SearchFilter::DEFAULT_ORDER[..6].to_vec(),
        };
        // Nine chips overflow a narrow main panel: scroll sideways, as Spotify's row does.
        let mut row = div().id("search-chips").overflow_x_scroll().flex().flex_none().gap_2().px_6().pt_4().pb_2();
        for (ix, filter) in chips.into_iter().enumerate() {
            row = row.child(chip(("search-chip", ix), filter.label(), current == filter).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.search_ui.filter = filter;
                    cx.notify();
                },
            )));
        }
        row.into_any_element()
    }

    fn render_browse_all(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.ensure_categories(cx);
        let cats = match &self.search_ui.categories {
            Some(Load::Ready(c)) => c.clone(),
            _ => return centered_message("", None),
        };
        let (cols, w) = tile_grid(self.main_w);
        let mut grid = div().grid().grid_cols(cols as u16).gap(px(24.));
        for (ix, cat) in cats.iter().enumerate() {
            grid = grid.child(self.render_category_tile(ix, cat, w, cx));
        }
        // Spotify: the heading's 48px row starts 48 below the panel top, the
        // tiles 8 below it.
        div()
            .id("browse-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px_6()
                    .pt(px(48.))
                    .pb_10()
                    .child(
                        div()
                            .h(px(48.))
                            .flex()
                            .items_end()
                            .text_2xl()
                            .line_height(px(29.))
                            .font_weight(FontWeight::BOLD)
                            .child("Browse all"),
                    )
                    .child(grid),
            )
            .into_any_element()
    }

    pub(super) fn render_category_tile(&mut self, ix: usize, cat: &Category, w: f32, cx: &mut Context<Self>) -> AnyElement {
        let name = cat.name.clone();
        let q = cat.name.to_string();
        let page = cat.uri.clone();
        let h = tile_height(w);
        let art = tile_art(w, h);
        // Spotify's tile art: a cover 45% of the tile wide, tilted 25°, its
        // centre at (85%, 65%) so it hangs off the bottom-right corner. The
        // tilted image comes pre-rotated on a canvas `art.size` square.
        let tilted = cat.image.as_deref().map(|u| crate::images::tilt_url(u, 25.));
        let art_el = self.image(tilted.as_deref(), art.size, cx).map(|image| {
            div()
                .absolute()
                .left(px(art.left))
                .top(px(art.top))
                .child(gpui::img(image).size(px(art.size)))
        });
        div()
            .id(("category", ix))
            .relative()
            .w(px(w))
            .h(px(h))
            .rounded_lg()
            .overflow_hidden()
            .cursor_pointer()
            .bg(cat.color)
            .children(art_el)
            .child(
                div()
                    .absolute()
                    .top(px(16.))
                    .left(px(16.))
                    .right(px((w * 0.3).round()))
                    .text_2xl()
                    .line_height(px(29.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::text())
                    .child(name),
            )
            .on_click(cx.listener(move |this, _, window, cx| match &page {
                Some(uri) => this.navigate(Route::Browse(uri.clone()), window, cx),
                None => this.run_search(&q, window, cx),
            }))
            .into_any_element()
    }

    fn render_search_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let results = match &self.search {
            None => return centered_message("", None),
            Some(Load::Loading) => return div().h(px(400.)).into_any_element(),
            Some(Load::Failed(e)) => return centered_message("Search failed", Some(e.clone())),
            Some(Load::Ready(r)) => r.clone(),
        };
        let filter = self.search_ui.filter;
        let empty = match filter {
            SearchFilter::All => {
                results.tracks.is_empty()
                    && results.artists.is_empty()
                    && results.albums.is_empty()
                    && results.playlists.is_empty()
                    && results.shows.is_empty()
                    && results.episodes.is_empty()
                    && results.audiobooks.is_empty()
            }
            SearchFilter::Songs => results.tracks.is_empty(),
            SearchFilter::Artists => results.artists.is_empty(),
            SearchFilter::Albums => results.albums.is_empty(),
            SearchFilter::Playlists => results.playlists.is_empty(),
            SearchFilter::Podcasts => results.shows.is_empty() && results.episodes.is_empty(),
            SearchFilter::Audiobooks => results.audiobooks.is_empty(),
            SearchFilter::Genres => results.genres.is_empty(),
        };
        if empty {
            return div()
                .h(px(400.))
                .child(centered_message(
                    &format!("No results found for \"{}\"", self.search_query.trim()),
                    Some("Please make sure your words are spelled correctly, or use fewer or different keywords.".into()),
                ))
                .into_any_element();
        }

        match filter {
            SearchFilter::All => self.render_search_all(&results, cx),
            SearchFilter::Songs => {
                let cols = RowCols::for_width(true, self.main_w);
                let cols = RowCols { added: false, ..cols };
                let mut table = div().flex().flex_col().pt_2().pb_10().child(table_header(cols));
                for (i, t) in results.tracks.iter().enumerate() {
                    table = table.child(self.render_track_row(RowSource::Search, i, t, cols, cx));
                }
                table.into_any_element()
            }
            SearchFilter::Artists => self.render_card_grid(30, results.artists.iter().map(Tile::artist).collect(), cx),
            SearchFilter::Albums => self.render_card_grid(31, results.albums.iter().map(Tile::album).collect(), cx),
            SearchFilter::Playlists => {
                self.render_card_grid(32, results.playlists.iter().map(Tile::playlist).collect(), cx)
            }
            // Spotify's "Podcasts & Shows" tab: a row of shows, then the episodes.
            SearchFilter::Podcasts => {
                let shows: Vec<Tile> = results.shows.iter().map(Tile::show).collect();
                let mut page = div().flex().flex_col().pb_10();
                if !shows.is_empty() {
                    page = page.child(self.render_card_section(33, "Podcasts", &shows, cx));
                }
                if !results.episodes.is_empty() {
                    let mut list = div().flex().flex_col().gap_2().px_6().pt_4().child(
                        div().h(px(48.)).flex().items_end().text_2xl().line_height(px(29.)).font_weight(FontWeight::BOLD).child("Episodes"),
                    );
                    for (i, t) in results.episodes.iter().enumerate() {
                        list = list.child(self.render_episode_row(RowSource::SearchEpisodes, i, t, true, cx));
                    }
                    page = page.child(list);
                }
                page.into_any_element()
            }
            SearchFilter::Audiobooks => {
                self.render_card_grid(34, results.audiobooks.iter().map(Tile::audiobook).collect(), cx)
            }
            // Spotify shows genres here as cards (artwork, name under it), not Browse tiles.
            SearchFilter::Genres => self.render_card_grid(35, results.genres.iter().map(Tile::browse).collect(), cx),
        }
    }

    fn render_card_grid(&mut self, sec: usize, tiles: Vec<Tile>, cx: &mut Context<Self>) -> AnyElement {
        let mut grid = div().flex().flex_wrap().px_3().pt_2().pb_10();
        for (i, tile) in tiles.into_iter().enumerate() {
            grid = grid.child(self.render_card(sec * 100 + i, tile, cx));
        }
        grid.into_any_element()
    }

    /// "All": top result, the first songs, then a shelf per type.
    fn render_search_all(&mut self, results: &crate::api::SearchResults, cx: &mut Context<Self>) -> AnyElement {
        // Top result: the first artist if its name matches, else a Spotify-made
        // playlist whose name matches (Daily Mix, Discover Weekly...), else the
        // first track.
        let q = self.search_query.trim().to_lowercase();
        // An artist with no photo is usually a namesake upload; a matching show wins then.
        let top_artist = results
            .artists
            .first()
            .filter(|a| a.name.to_lowercase().starts_with(&q) && !a.images.is_empty())
            .cloned();
        let top_show = results.shows.first().filter(|s| !q.is_empty() && s.name.to_lowercase().starts_with(&q)).cloned();
        let top_mix = results
            .playlists
            .iter()
            .find(|p| !q.is_empty() && p.owner.id == "spotify" && p.name.to_lowercase().starts_with(&q))
            .cloned();
        // Each candidate: (cover, title, subtitle, what a click does).
        enum TopClick {
            Open(Route),
            PlayFirstSong,
        }
        let top = if let Some(a) = top_artist {
            let tile = Tile::artist(&a);
            Some((tile.clone(), tile.title.clone(), SharedString::from("Artist"), TopClick::Open(tile.route)))
        } else if let Some(sh) = top_show {
            let tile = Tile::show(&sh);
            let sub = if sh.publisher.is_empty() { "Podcast".to_string() } else { format!("Podcast • {}", sh.publisher) };
            Some((tile.clone(), tile.title.clone(), sub.into(), TopClick::Open(tile.route)))
        } else if let Some(p) = top_mix {
            let tile = Tile::playlist(&p);
            Some((tile.clone(), tile.title.clone(), "Playlist • Spotify".into(), TopClick::Open(tile.route)))
        } else {
            results.tracks.first().map(|t| {
                let tile = Tile {
                    title: t.name.clone().into(),
                    subtitle: t.artist_names().into(),
                    image: t.image(300),
                    route: Route::Search(String::new()),
                    kind: crate::app::TileKind::Album,
                };
                (tile, t.name.clone().into(), format!("Song • {}", t.artist_names()).into(), TopClick::PlayFirstSong)
            })
        };
        let top_card = match top {
            Some((tile, title, sub, click)) => {
                let cover = self.tile_cover(&tile, px(92.), px(6.), cx);
                let round = tile.kind == crate::app::TileKind::Artist;
                let play_route = match &click {
                    TopClick::Open(r) => Some(r.clone()),
                    TopClick::PlayFirstSong => None,
                };
                let playing = play_route.as_ref().is_some_and(|r| self.playback.is_current_context(r) && self.playback.playing);
                let play_btn = super::big_play("top-result-play", px(48.), playing).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        match &play_route {
                            Some(r) => this.play_route(r, cx),
                            None => this.play_from(&RowSource::Search, 0, cx),
                        }
                    },
                ));
                top_result_card(top_result_width(self.main_w), cover, round, title, sub, play_btn, playing)
                    .on_click(cx.listener(move |this, _, window, cx| match &click {
                        TopClick::Open(r) => this.navigate(r.clone(), window, cx),
                        TopClick::PlayFirstSong => this.play_from(&RowSource::Search, 0, cx),
                    }))
                    .into_any_element()
            }
            None => div().into_any_element(),
        };

        let mut songs = div().flex().flex_col();
        for (i, t) in results.tracks.iter().take(4).enumerate() {
            songs = songs.child(self.render_search_song(i, t, cx));
        }

        let heading = |title: &'static str| {
            div().h(px(48.)).flex().items_end().text_2xl().line_height(px(29.)).font_weight(FontWeight::BOLD).child(title)
        };
        // Spotify's All tab: sections 32 apart, the first 32 below the chips.
        let mut page = div()
            .flex()
            .flex_col()
            .gap_8()
            .px_6()
            .pt_8()
            .pb_10()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .w(px(top_result_width(self.main_w)))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(heading("Top result"))
                            .child(top_card),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(heading("Songs"))
                            .child(songs),
                    ),
            );
        let sections: Vec<(&str, Vec<Tile>)> = vec![
            ("Artists", results.artists.iter().map(Tile::artist).collect()),
            ("Albums", results.albums.iter().map(Tile::album).collect()),
            ("Playlists", results.playlists.iter().map(Tile::playlist).collect()),
            ("Podcasts", results.shows.iter().map(Tile::show).collect()),
            ("Episodes", results.episodes.iter().filter_map(Tile::episode).collect()),
            ("Audiobooks", results.audiobooks.iter().map(Tile::audiobook).collect()),
        ];
        for (i, (title, tiles)) in sections.into_iter().enumerate() {
            if !tiles.is_empty() {
                page = page.child(self.render_card_section(20 + i, title, &tiles, cx));
            }
        }
        page.into_any_element()
    }

    /// A song beside the top result, laid out like Spotify's: 40px cover
    /// (a play button over it on hover), title and artists, then the like
    /// button, duration and "more" at the right. No number column.
    fn render_search_song(&mut self, ix: usize, track: &crate::api::Track, cx: &mut Context<Self>) -> AnyElement {
        let current = self.playback.current().is_some_and(|t| t.uri == track.uri);
        let playing = current && self.playback.playing;
        let liked = self.is_liked(track);
        let cover = self.cover(track.image(64).as_deref(), px(40.), px(4.), false, cx);
        let hkey: SharedString = format!("search-song-{ix}").into();
        let ht = self.hover_t(&hkey);
        let track_id = track.id.clone();
        let menu_track = track.clone();
        let menu_btn_track = track.clone();
        let mut artists = div().flex().min_w_0().truncate().text_sm().line_height(px(19.)).text_color(theme::subdued());
        for (i, a) in track.artists.iter().enumerate() {
            if i > 0 {
                artists = artists.child(", ");
            }
            let route = a.id.clone().map(Route::Artist);
            artists = artists.child(
                div()
                    .id((SharedString::from(format!("search-song-artist-{ix}")), i))
                    .hover(|s| s.text_color(theme::text()).underline())
                    .child(a.name.clone())
                    .when_some(route, |d, route| {
                        d.on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.navigate(route.clone(), window, cx)
                        }))
                    }),
            );
        }
        div()
            .id(("search-song", ix))
            .on_hover(self.on_hover_fade(hkey, cx))
            .group("search-song")
            .h(px(56.))
            .pl(px(9.))
            .pr_4()
            .flex()
            .items_center()
            .gap_3()
            .rounded(px(4.))
            .bg(super::fade(theme::row_hover(), ht))
            .child(
                div()
                    .id(("search-song-cover", ix))
                    .relative()
                    .flex_none()
                    .size(px(40.))
                    .child(cover)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size(px(40.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(gpui::rgba(0x00000080))
                            .opacity(if playing { 1. } else { 0. })
                            .group_hover("search-song", |s| s.opacity(1.))
                            .child(super::icon(if playing { "pause" } else { "play" }, px(16.), theme::text())),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if playing { this.toggle_play(cx) } else { this.play_from(&RowSource::Search, ix, cx) }
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_base()
                            .line_height(px(22.))
                            .text_color(if current { theme::green() } else { theme::text() })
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
                            .child(artists),
                    ),
            )
            .child(
                div()
                    .id(("search-song-like", ix))
                    .flex_none()
                    .opacity(if liked { 1. } else { 0. })
                    .group_hover("search-song", |s| s.opacity(1.))
                    .cursor_pointer()
                    .child(super::icon(
                        if liked { "check_circle" } else { "heart" },
                        px(16.),
                        if liked { theme::green() } else { theme::subdued() },
                    ))
                    .when_some(track_id, |d, id| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_like(id.clone(), cx)
                        }))
                    }),
            )
            .child(
                div()
                    .w(px(46.))
                    .flex_none()
                    .text_right()
                    .text_sm()
                    .text_color(theme::subdued())
                    .child(crate::app::fmt_ms(track.duration_ms)),
            )
            .child(
                div()
                    .id(("search-song-more", ix))
                    .flex_none()
                    .opacity(0.)
                    .group_hover("search-song", |s| s.opacity(1.))
                    .cursor_pointer()
                    .child(super::icon("dots", px(16.), theme::text()))
                    .on_mouse_down(gpui::MouseButton::Left, Root::menu_handler(menu_btn_track, cx)),
            )
            .on_mouse_down(gpui::MouseButton::Right, Root::menu_handler(menu_track, cx))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                if ev.click_count() >= 2 {
                    this.play_from(&RowSource::Search, ix, cx);
                }
            }))
            .into_any_element()
    }
}

/// Where a Browse tile's tilted art goes: the rotated square's bounding box.
#[derive(Debug, PartialEq)]
struct TileArt {
    left: f32,
    top: f32,
    size: f32,
}

fn tile_art(w: f32, h: f32) -> TileArt {
    let side = w * 0.45;
    let (sin, cos) = 25f32.to_radians().sin_cos();
    let size = (side * (sin + cos)).round();
    TileArt { left: (w * 0.851 - size / 2.).round(), top: (h * 0.6466 - size / 2.).round(), size }
}

/// Spotify's top result: #181818 card, 20px in, 92px cover with a soft drop
/// shadow, 32px bold title; #282828 and a green play button on hover.
fn top_result_card(
    width: f32,
    cover: AnyElement,
    round: bool,
    title: SharedString,
    subtitle: SharedString,
    play: gpui::Stateful<gpui::Div>,
    playing: bool,
) -> gpui::Stateful<gpui::Div> {
    let shadow = gpui::BoxShadow {
        color: hsla(0., 0., 0., 0.5),
        offset: gpui::point(px(0.), px(8.)),
        blur_radius: px(24.),
        spread_radius: px(0.),
    };
    div()
        .id("top-result")
        .group("top-result")
        .relative()
        .h(px(226.))
        .p_5()
        .rounded_lg()
        .bg(rgb_hex(0x181818))
        .hover(|s| s.bg(rgb_hex(0x282828)))
        .cursor_pointer()
        .flex()
        .flex_col()
        .gap_5()
        .child(
            div()
                .size(px(92.))
                .flex_none()
                .when_else(round, |d| d.rounded_full(), |d| d.rounded(px(6.)))
                .shadow(vec![shadow])
                .child(cover),
        )
        .child(
            // gpui only truncates text with a definite width.
            div()
                .w(px(width - 40.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(32.))
                        .line_height(px(38.))
                        .pb_1()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::text())
                        .truncate()
                        .child(title),
                )
                .child(div().text_sm().line_height(px(19.)).text_color(theme::subdued()).truncate().child(subtitle)),
        )
        .child(
            div()
                .absolute()
                .right(px(20.))
                .bottom(px(20.))
                .opacity(if playing { 1. } else { 0. })
                .group_hover("top-result", |s| s.opacity(1.))
                .child(play),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chips_follow_spotifys_order() {
        let mut r = crate::api::SearchResults::default();
        let order: Vec<String> =
            ["TRACKS", "VIDEOS", "ARTISTS", "PLAYLISTS", "ALBUMS", "EPISODES", "PODCASTS", "AUDIOBOOKS", "GENRES"]
                .iter()
                .map(|s| s.to_string())
                .collect();
        use SearchFilter::*;
        // No audiobooks/genres in the results: their chips hide.
        assert_eq!(chip_order(&order, &r), [All, Songs, Artists, Playlists, Albums, Podcasts]);
        r.audiobooks.push(serde_json::from_value(serde_json::json!({"id": "b", "name": "B"})).unwrap());
        r.genres.push(crate::pathfinder::BrowseTile { title: "G".into(), image: None, color: None, uri: "spotify:page:g".into() });
        assert_eq!(chip_order(&order, &r), [All, Songs, Artists, Playlists, Albums, Podcasts, Audiobooks, Genres]);
        // Artists first for a band; missing types follow in the default order.
        let order = vec!["ARTISTS".to_string(), "GENRES".to_string()];
        assert_eq!(chip_order(&order, &r), [All, Artists, Genres, Songs, Playlists, Albums, Podcasts, Audiobooks]);
        // The Web API sends no order.
        assert_eq!(chip_order(&[], &r), SearchFilter::DEFAULT_ORDER);
    }

    #[test]
    fn category_color_is_stable_and_in_range() {
        let a = category_color("Pop");
        assert_eq!(a, category_color("Pop"));
        assert_ne!(a, category_color("Rock"));
        for n in FALLBACK_GENRES {
            let c = category_color(n);
            assert!((0.0..=1.0).contains(&c.h) && c.s <= 0.9 && (0.3..0.5).contains(&c.l));
        }
    }

    #[test]
    fn browse_tiles_match_spotify() {
        // 1076px panel: four 239px tiles (measured on the web player).
        assert_eq!(tile_grid(1076.), (4, 239.));
        let (n, w) = tile_grid(916.);
        assert_eq!(n, 3);
        assert!((w - 273.33).abs() < 0.02);
        assert_eq!(tile_height(275.), 154.);
        // Art: 124px square tilted 25deg -> 165px box, centred near (234, 100).
        let art = tile_art(275., 154.5);
        assert_eq!(art.size, 164.);
        assert!((art.left + art.size / 2. - 234.).abs() <= 1.);
        assert!((art.top + art.size / 2. - 99.9).abs() <= 1.);
    }

    #[test]
    fn top_result_spans_two_columns() {
        assert_eq!(top_result_width(1076.), 404.);
    }

    #[test]
    fn fallback_is_nonempty() {
        assert!(fallback_categories().len() >= 20);
    }
}
