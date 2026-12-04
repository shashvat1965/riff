//! The Search page: "Browse all" category grid, filter chips and results.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, hsla, px,
};

use super::pages::{RowCols, RowSource, centered_message, table_header};
use super::text_input::{TextInput, TextInputEvent};
use super::{When, cover_img};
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
    Episodes,
}

impl SearchFilter {
    const ALL: [(SearchFilter, &'static str); 7] = [
        (SearchFilter::All, "All"),
        (SearchFilter::Songs, "Songs"),
        (SearchFilter::Artists, "Artists"),
        (SearchFilter::Albums, "Albums"),
        (SearchFilter::Playlists, "Playlists"),
        (SearchFilter::Podcasts, "Podcasts"),
        (SearchFilter::Episodes, "Episodes"),
    ];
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
            TextInputEvent::Change(text) => {
                if *this.route() != Route::Search {
                    this.navigate(Route::Search, window, cx);
                }
                this.set_search_query(text.clone(), cx);
            }
            TextInputEvent::Escape => {
                window.focus(&this.root_focus);
                cx.notify();
            }
            TextInputEvent::Submit => {}
        })
        .detach();
    }

    /// Set the search text (box and results) from code: category tiles, the clear button.
    pub fn run_search(&mut self, q: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search_ui.input.update(cx, |i, cx| i.set_text(q, cx));
        if *self.route() != Route::Search {
            self.navigate(Route::Search, window, cx);
        }
        self.set_search_query(q.to_string(), cx);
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
        let mut row = div().flex().flex_none().gap_2().px_6().pt_4().pb_1();
        for (ix, (filter, label)) in SearchFilter::ALL.into_iter().enumerate() {
            let active = current == filter;
            row = row.child(
                div()
                    .id(("search-chip", ix))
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
                        this.search_ui.filter = filter;
                        cx.notify();
                    })),
            );
        }
        row.into_any_element()
    }

    fn render_browse_all(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.ensure_categories(cx);
        let cats = match &self.search_ui.categories {
            Some(Load::Ready(c)) => c.clone(),
            _ => return centered_message("", None),
        };
        let mut grid = div().flex().flex_wrap().gap_4();
        for (ix, cat) in cats.iter().enumerate() {
            grid = grid.child(self.render_category_tile(ix, cat, cx));
        }
        // Spacers keep the last row's tiles the same width as the rest.
        for _ in 0..8 {
            grid = grid.child(div().h(px(0.)).flex_grow().flex_basis(px(180.)).min_w(px(180.)));
        }
        div()
            .id("browse-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .p_6()
                    .pb_10()
                    .child(div().text_2xl().font_weight(FontWeight::BOLD).child("Browse all"))
                    .child(grid),
            )
            .into_any_element()
    }

    pub(super) fn render_category_tile(&mut self, ix: usize, cat: &Category, cx: &mut Context<Self>) -> AnyElement {
        let name = cat.name.clone();
        let q = cat.name.to_string();
        let page = cat.uri.clone();
        // Spotify's tile art: a cover tilted 25° and tucked into the corner.
        let tilted = cat.image.as_deref().map(|u| crate::images::tilt_url(u, 25.));
        let art = self.image(tilted.as_deref(), 128., cx).map(|image| {
            div()
                .absolute()
                .right(px(-22.))
                .bottom(px(-14.))
                .child(gpui::img(image).size(px(128.)))
        });
        div()
            .id(("category", ix))
            .relative()
            .h(px(186.))
            .min_w(px(180.))
            .flex_basis(px(180.))
            .flex_grow()
            .rounded_lg()
            .overflow_hidden()
            .cursor_pointer()
            .bg(cat.color)
            .hover(|s| s.opacity(0.92))
            .child(
                div()
                    .absolute()
                    .top(px(16.))
                    .left(px(16.))
                    .right(px(16.))
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::text())
                    .child(name),
            )
            .children(art)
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
            }
            SearchFilter::Songs => results.tracks.is_empty(),
            SearchFilter::Artists => results.artists.is_empty(),
            SearchFilter::Albums => results.albums.is_empty(),
            SearchFilter::Playlists => results.playlists.is_empty(),
            SearchFilter::Podcasts => results.shows.is_empty(),
            SearchFilter::Episodes => results.episodes.is_empty(),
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
            SearchFilter::Podcasts => self.render_card_grid(33, results.shows.iter().map(Tile::show).collect(), cx),
            SearchFilter::Episodes => {
                let mut list = div().flex().flex_col().pt_2().pb_10();
                for (i, t) in results.episodes.iter().enumerate() {
                    list = list.child(self.render_episode_row(RowSource::SearchEpisodes, i, t, true, cx));
                }
                list.into_any_element()
            }
        }
    }

    fn render_card_grid(&mut self, sec: usize, tiles: Vec<Tile>, cx: &mut Context<Self>) -> AnyElement {
        let mut grid = div().flex().flex_wrap().gap_1().px_3().pt_2().pb_10();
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
        let top_card = if let Some(a) = top_artist {
            let tile = Tile::artist(&a);
            let cover = self.tile_cover(&tile, px(92.), px(6.), cx);
            let route = tile.route.clone();
            top_result_card(cover, tile.title.clone(), "Artist".into())
                .on_click(cx.listener(move |this, _, window, cx| this.navigate(route.clone(), window, cx)))
                .into_any_element()
        } else if let Some(sh) = top_show {
            let tile = Tile::show(&sh);
            let cover = self.tile_cover(&tile, px(92.), px(6.), cx);
            let route = tile.route.clone();
            let sub = if sh.publisher.is_empty() { "Podcast".to_string() } else { format!("Podcast • {}", sh.publisher) };
            top_result_card(cover, tile.title.clone(), sub.into())
                .on_click(cx.listener(move |this, _, window, cx| this.navigate(route.clone(), window, cx)))
                .into_any_element()
        } else if let Some(p) = top_mix {
            let tile = Tile::playlist(&p);
            let cover = self.tile_cover(&tile, px(92.), px(6.), cx);
            let route = tile.route.clone();
            top_result_card(cover, tile.title.clone(), "Playlist • Spotify".into())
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
                            .w(px((self.main_w * 0.4 - 36.).clamp(240., 420.)))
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
            ("Podcasts", results.shows.iter().map(Tile::show).collect()),
            ("Episodes", results.episodes.iter().filter_map(Tile::episode).collect()),
        ];
        for (i, (title, tiles)) in sections.into_iter().enumerate() {
            if !tiles.is_empty() {
                page = page.child(self.render_card_section(20 + i, title, &tiles, cx));
            }
        }
        page.into_any_element()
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn fallback_is_nonempty() {
        assert!(fallback_categories().len() >= 20);
    }
}
