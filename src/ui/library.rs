//! "Your Library" sidebar: type chips, in-library search, sort menu,
//! list/compact view and a collapsible icon rail.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px, uniform_list,
};

use super::text_input::{TextInput, TextInputEvent};
use super::{PopupKind, When, icon};
use crate::app::{Load, Root, Route, Tile, TileKind};
use crate::theme;

/// 420 is the logged-out web default; signed in with the Now Playing panel
/// open Spotify keeps the library narrow so the main view isn't squeezed.
const EXPANDED_W: f32 = 300.;
const RAIL_W: f32 = 72.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LibSort {
    Recents,
    RecentlyAdded,
    Alphabetical,
    Creator,
}

impl LibSort {
    const ALL: [(LibSort, &'static str); 4] = [
        (LibSort::Recents, "Recents"),
        (LibSort::RecentlyAdded, "Recently Added"),
        (LibSort::Alphabetical, "Alphabetical"),
        (LibSort::Creator, "Creator"),
    ];

    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|(s, _)| *s == self).map(|(_, l)| *l).unwrap_or("Recents")
    }
}

/// Library-sidebar state hung off `Root`.
pub struct LibraryUi {
    pub input: Entity<TextInput>,
    pub query: String,
    pub search_open: bool,
    pub sort: LibSort,
    pub compact: bool,
    pub collapsed: bool,
    pub menu_open: bool,
    /// Routes of library items opened this session, most recent first.
    pub recent: Vec<Route>,
    /// The folder the list is showing (its hash), or the top level.
    pub folder: Option<String>,
}

impl LibraryUi {
    pub fn new(cx: &mut Context<Root>) -> Self {
        LibraryUi {
            input: cx.new(|cx| TextInput::new("Search in Your Library", cx)),
            query: String::new(),
            search_open: false,
            sort: LibSort::Recents,
            compact: false,
            collapsed: false,
            menu_open: false,
            recent: Vec::new(),
            folder: None,
        }
    }

    /// Remember that a library item was just opened (drives "Recents").
    pub fn touch(&mut self, route: &Route) {
        if matches!(route, Route::Home | Route::Search(_)) {
            return;
        }
        self.recent.retain(|r| r != route);
        self.recent.insert(0, route.clone());
        self.recent.truncate(200);
    }
}

// ------------------------------------------------------------ pure logic

fn matches_query(t: &Tile, q: &str) -> bool {
    q.is_empty() || t.title.to_lowercase().contains(q) || t.subtitle.to_lowercase().contains(q)
}

fn matches_kind(t: &Tile, kind: Option<TileKind>) -> bool {
    match kind {
        None => true,
        Some(TileKind::Playlist) => matches!(t.kind, TileKind::Playlist | TileKind::Liked | TileKind::Folder),
        Some(k) => t.kind == k,
    }
}

/// Who made this item: playlist owner, album artist, or the artist itself.
fn creator(t: &Tile) -> String {
    match t.kind {
        TileKind::Artist => t.title.to_lowercase(),
        TileKind::Liked => String::new(),
        _ => t.subtitle.rsplit('•').next().unwrap_or("").trim().to_lowercase(),
    }
}

/// Your Library with folders: at the top level, playlists inside a folder
/// give way to the folder's own row (placed where its first playlist was);
/// inside a folder, only what it holds.
pub fn apply_folders(tiles: &[Tile], root: &crate::spot::Rootlist, folder: Option<&str>) -> Vec<Tile> {
    let folder_tile = |hash: &str| {
        root.folder(hash).map(|f| Tile::folder(&f.hash, &f.name, root.playlist_count(&f.hash)))
    };
    match folder.and_then(|h| root.folder(h)) {
        Some(f) => {
            let mut out: Vec<Tile> = f.folders.iter().filter_map(|h| folder_tile(h)).collect();
            out.extend(f.playlists.iter().filter_map(|id| {
                tiles.iter().find(|t| t.route == Route::Playlist(id.clone())).cloned()
            }));
            out
        }
        None => {
            let mut out = Vec::with_capacity(tiles.len());
            let mut placed = std::collections::HashSet::new();
            for t in tiles {
                let Route::Playlist(id) = &t.route else {
                    out.push(t.clone());
                    continue;
                };
                // The outermost folder this playlist is in, if any.
                let mut top = root.folder_of(id).map(|f| f.hash.clone());
                while let Some(parent) = top.as_ref().and_then(|h| root.folder(h)).and_then(|f| f.parent.clone()) {
                    top = Some(parent);
                }
                match top {
                    None => out.push(t.clone()),
                    Some(h) => {
                        if placed.insert(h.clone()) {
                            out.extend(folder_tile(&h));
                        }
                    }
                }
            }
            // Empty folders (or ones holding only playlists not in the list)
            // go right after the pinned rows.
            let at = out.iter().take_while(|t| matches!(t.kind, TileKind::Liked) || t.route == Route::Episodes).count();
            for h in &root.top_folders {
                if !placed.contains(h) {
                    if let Some(t) = folder_tile(h) {
                        out.insert(at, t);
                    }
                }
            }
            out
        }
    }
}

/// Apply the type chip, the in-library query and the sort order.
///
/// `tiles` is in load order, which is the order Spotify returns (saved albums
/// newest first), so "Recently Added" keeps it as is; "Recents" floats items
/// opened this session to the top, most recent first.
pub fn filter_sort(
    tiles: &[Tile],
    kind: Option<TileKind>,
    query: &str,
    sort: LibSort,
    recent: &[Route],
) -> Vec<Tile> {
    let q = query.trim().to_lowercase();
    let mut out: Vec<Tile> =
        tiles.iter().filter(|t| matches_kind(t, kind) && matches_query(t, &q)).cloned().collect();
    match sort {
        LibSort::RecentlyAdded => {}
        LibSort::Recents => {
            out.sort_by_cached_key(|t| recent.iter().position(|r| *r == t.route).unwrap_or(usize::MAX))
        }
        LibSort::Alphabetical => out.sort_by_cached_key(|t| t.title.to_lowercase()),
        LibSort::Creator => out.sort_by_cached_key(|t| (creator(t), t.title.to_lowercase())),
    }
    out
}

// -------------------------------------------------------------- rendering

impl Root {
    pub fn wire_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.lib.input.clone();
        cx.subscribe_in(&input, window, |this, _, ev: &TextInputEvent, window, cx| match ev {
            TextInputEvent::Change(text) => {
                this.lib.query = text.clone();
                cx.notify();
            }
            TextInputEvent::Escape => {
                this.close_library_search(window, cx);
            }
            TextInputEvent::Submit => {}
        })
        .detach();
    }

    fn close_library_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lib.input.update(cx, |i, cx| i.set_text("", cx));
        self.lib.query.clear();
        self.lib.search_open = false;
        window.focus(&self.root_focus);
        cx.notify();
    }

    fn library_items(&self) -> Vec<Tile> {
        match &self.library {
            Load::Ready(tiles) => {
                // Searching looks through everything; otherwise folders hold their playlists.
                let shown = match (&self.rootlist, self.lib.query.trim().is_empty()) {
                    (Some(root), true) => apply_folders(tiles, root, self.lib.folder.as_deref()),
                    _ => tiles.clone(),
                };
                filter_sort(&shown, self.lib_filter, &self.lib.query, self.lib.sort, &self.lib.recent)
            }
            _ => Vec::new(),
        }
    }

    /// Inside a folder: a back row with its name above the list.
    fn with_folder_header(&mut self, body: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let Some(hash) = self.lib.folder.clone() else { return body };
        let name = self.folder_name(&hash);
        let parent = self.rootlist.as_ref().and_then(|r| r.folder(&hash)).and_then(|f| f.parent.clone());
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("lib-folder-back")
                    .mx_2()
                    .px_2()
                    .h(px(40.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::row_hover()))
                    .child(icon("chevron_left", px(16.), theme::subdued()))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).truncate().child(SharedString::from(name)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.lib.folder = parent.clone();
                        cx.notify();
                    })),
            )
            .child(body)
            .into_any_element()
    }

    pub fn render_library(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.lib.collapsed {
            self.render_library_rail(cx)
        } else {
            self.render_library_full(cx)
        }
    }

    fn library_list(&mut self, count: usize, rail: bool, cx: &mut Context<Self>) -> AnyElement {
        uniform_list(
            "library-list",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let items = this.library_items();
                range
                    .filter_map(|ix| items.get(ix).cloned().map(|t| (ix, t)))
                    .map(|(ix, tile)| {
                        if rail {
                            this.render_rail_row(ix, tile, cx)
                        } else {
                            this.render_library_row(ix, tile, cx)
                        }
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .px_2()
        .into_any_element()
    }

    /// 72px icon-only rail of covers.
    fn render_library_rail(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let count = self.library_items().len();
        let body = match &self.library {
            Load::Ready(_) => self.library_list(count, true, cx),
            _ => div().flex_1().into_any_element(),
        };
        div()
            .w(px(RAIL_W))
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
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .pt_3()
                    .pb_2()
                    .child(
                        div()
                            .id("lib-expand")
                            .size(px(40.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(theme::subdued())
                            .hover(|s| s.text_color(theme::text()))
                            .child(icon("library", px(24.), theme::subdued()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.lib.collapsed = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("lib-plus-rail")
                            .size(px(32.))
                            .rounded_full()
                            .bg(theme::elevated())
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::highlight()))
                            .child(icon("plus", px(16.), theme::subdued()))
                            .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                                this.toggle_popup(PopupKind::Library, ev.position(), cx)
                            })),
                    ),
            )
            .child(body)
    }

    fn render_library_full(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let items = self.library_items();
        let count = items.len();
        let filter = self.lib_filter;
        let searching = !self.lib.query.trim().is_empty();

        let chip = |id: &'static str, label: &'static str, kind: TileKind, cx: &mut Context<Self>| {
            let active = filter == Some(kind);
            div()
                .id(id)
                .flex_none()
                // Like Spotify: once a type is picked only it (and the x) shows.
                .when(filter.is_some() && !active, |d| d.hidden())
                .h(px(32.))
                .px_3()
                .flex()
                .items_center()
                .rounded_full()
                .cursor_pointer()
                .text_sm()
                .when_else(
                    active,
                    |d| d.bg(theme::text()).text_color(gpui::black()).hover(|s| s.bg(gpui::rgb(0xf0f0f0))),
                    |d| d.bg(gpui::rgba(0xffffff12)).hover(|s| s.bg(theme::row_hover())),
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
            Load::Ready(_) if count == 0 => div()
                .p_4()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().font_weight(FontWeight::BOLD).child(if searching {
                    format!("Couldn't find \"{}\"", self.lib.query.trim())
                } else {
                    "Nothing here yet".to_string()
                }))
                .child(div().text_xs().text_color(theme::subdued()).child(if searching {
                    "Try searching again using a different spelling or keyword."
                } else {
                    "Items you save will show up here."
                }))
                .into_any_element(),
            Load::Ready(_) => self.library_list(count, false, cx),
        };
        let body = self.with_folder_header(body, cx);

        // Search-in-library: a magnifier that expands into an inline field.
        let search = if self.lib.search_open {
            let handle = self.lib.input.focus_handle(cx);
            div()
                .id("lib-search-field")
                .flex_1()
                .min_w_0()
                .h(px(32.))
                .rounded(px(4.))
                .bg(theme::highlight())
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .on_mouse_down(MouseButton::Left, cx.listener(move |_, _, window, _| window.focus(&handle)))
                .child(icon("search", px(16.), theme::text()))
                .child(div().flex_1().min_w_0().overflow_hidden().child(self.lib.input.clone()))
                .when(searching, |d| {
                    d.child(
                        div()
                            .id("lib-search-clear")
                            .cursor_pointer()
                            .child(icon("close", px(14.), theme::subdued()))
                            .on_click(cx.listener(|this, _, window, cx| this.close_library_search(window, cx))),
                    )
                })
                .into_any_element()
        } else {
            div()
                .id("lib-search-btn")
                .size(px(32.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(theme::elevated()))
                .child(icon("search", px(16.), theme::subdued()))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.lib.search_open = true;
                    window.focus(&this.lib.input.focus_handle(cx));
                    cx.notify();
                }))
                .into_any_element()
        };

        let sort_btn = div()
            .id("lib-sort")
            .flex_none()
            .h(px(32.))
            .px_2()
            .rounded_full()
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .text_sm()
            .text_color(theme::subdued())
            .hover(|s| s.text_color(theme::text()).bg(theme::elevated()))
            .child(self.lib.sort.label())
            .child(icon("list", px(16.), theme::subdued()))
            .on_click(cx.listener(|this, _, _, cx| {
                this.lib.menu_open = !this.lib.menu_open;
                cx.notify();
            }));

        let menu = self.lib.menu_open.then(|| self.render_sort_menu(cx));

        div()
            .relative()
            .w(px(EXPANDED_W))
            .flex_none()
            .h_full()
            .rounded_lg()
            .bg(theme::surface())
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // Measured: 16 px in, title 16 px bold white, "+ Create" pill 35 px tall.
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pl(px(20.))
                    .pr_4()
                    .pt_4()
                    .pb_2()
                    .child(
                        div()
                            .id("lib-collapse")
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .text_color(theme::text())
                            .font_weight(FontWeight::BOLD)
                            .text_base()
                            .child("Your Library")
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.lib.search_open {
                                    this.close_library_search(window, cx);
                                }
                                this.lib.menu_open = false;
                                this.lib.collapsed = true;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("lib-plus")
                            .h(px(35.))
                            .px_4()
                            .rounded_full()
                            .bg(theme::elevated())
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .hover(|s| s.bg(theme::highlight()))
                            .child(icon("plus", px(16.), theme::subdued()))
                            .child("Create")
                            .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                                this.toggle_popup(PopupKind::Library, ev.position(), cx)
                            })),
                    ),
            )
            .child(
                div()
                    .id("lib-chips")
                    .overflow_x_scroll()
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
                                .bg(gpui::rgba(0xffffff12))
                                .hover(|s| s.bg(theme::row_hover()))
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
                    .child(chip("chip-ar", "Artists", TileKind::Artist, cx))
                    .child(chip("chip-pod", "Podcasts", TileKind::Show, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_4()
                    .pb_1()
                    .child(search)
                    .when(!self.lib.search_open, |d| d.child(div().flex_1()))
                    .child(sort_btn),
            )
            .child(body)
            .children(menu)
    }

    /// Dropdown with the sort options and the list/compact switch. A full-panel
    /// backdrop underneath closes it on any outside click.
    fn render_sort_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let sort = self.lib.sort;
        let compact = self.lib.compact;

        let item = |id: (&'static str, usize), label: &'static str, active: bool| {
            div()
                .id(id)
                .h(px(36.))
                .px_2()
                .rounded(px(2.))
                .flex()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .text_sm()
                .when_else(
                    active,
                    |d| d.text_color(theme::green()),
                    |d| d.text_color(theme::text()),
                )
                .hover(|s| s.bg(theme::tile()))
                .child(label)
                .when(active, |d| d.child(icon("check", px(16.), theme::green())))
        };
        let header = |label: &'static str| {
            div().px_2().pt_2().pb_1().text_xs().font_weight(FontWeight::BOLD).text_color(theme::dim()).child(label)
        };

        let mut menu = div()
            .id("lib-sort-menu")
            .absolute()
            .top(px(158.))
            .right(px(16.))
            .w(px(200.))
            .p_1()
            .rounded_md()
            .bg(theme::press())
            .shadow_lg()
            .occlude()
            .flex()
            .flex_col()
            .child(header("Sort by"));
        for (ix, (s, label)) in LibSort::ALL.into_iter().enumerate() {
            menu = menu.child(item(("sort-opt", ix), label, sort == s).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.lib.sort = s;
                    this.lib.menu_open = false;
                    cx.notify();
                },
            )));
        }
        menu = menu
            .child(div().h(px(1.)).mx_1().my_1().bg(theme::divider()))
            .child(header("View as"))
            .child(item(("view-opt", 0), "Compact", compact).on_click(cx.listener(|this, _, _, cx| {
                this.lib.compact = true;
                this.lib.menu_open = false;
                cx.notify();
            })))
            .child(item(("view-opt", 1), "List", !compact).on_click(cx.listener(|this, _, _, cx| {
                this.lib.compact = false;
                this.lib.menu_open = false;
                cx.notify();
            })));

        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("lib-menu-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.lib.menu_open = false;
                        cx.notify();
                    })),
            )
            .child(menu)
            .into_any_element()
    }

    fn render_rail_row(&mut self, ix: usize, tile: Tile, cx: &mut Context<Self>) -> AnyElement {
        let selected = *self.route() == tile.route;
        let cover = self.tile_cover(&tile, px(48.), px(4.), cx);
        let route = tile.route.clone();
        div()
            .id(("lib-rail-row", ix))
            .on_mouse_down(MouseButton::Right, Self::item_menu_handler(tile.clone(), cx))
            .h(px(64.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .when_else(
                selected,
                |d| d.bg(theme::highlight()),
                |d| d.hover(|s| s.bg(theme::row_hover())),
            )
            .child(cover)
            .on_click(cx.listener(move |this, _, window, cx| this.navigate(route.clone(), window, cx)))
            .into_any_element()
    }

    fn render_library_row(&mut self, ix: usize, tile: Tile, cx: &mut Context<Self>) -> AnyElement {
        let compact = self.lib.compact;
        let selected = *self.route() == tile.route;
        let pinned = tile.kind == TileKind::Liked;
        let playing_ctx = self.playback.is_current_context(&tile.route);
        let is_playing = playing_ctx && self.playback.playing;
        let route = tile.route.clone();
        let play_route = tile.route.clone();
        let hkey: SharedString = format!("lib-row-{ix}").into();
        let ht = self.hover_t(&hkey);

        let row = div()
            .id(("lib-row", ix))
            .on_mouse_down(MouseButton::Right, Self::item_menu_handler(tile.clone(), cx))
            .on_hover(self.on_hover_fade(hkey, cx))
            .w_full()
            .group("lib-row")
            .flex()
            .items_center()
            .gap_3()
            .rounded_md()
            .cursor_pointer()
            .when_else(
                selected,
                |d| d.bg(super::mix(theme::highlight(), theme::press(), ht)),
                |d| d.bg(super::fade(theme::row_hover(), ht)),
            );

        let row = if compact {
            row.h(px(36.))
                .px_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_baseline()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .max_w(px(160.))
                                .truncate()
                                .text_base()
                                .when(playing_ctx, |d| d.text_color(theme::green()))
                                .child(tile.title.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .text_color(theme::subdued())
                                .child(tile.subtitle.clone()),
                        ),
                )
        } else {
            let cover = self.tile_cover(&tile, px(48.), px(4.), cx);
            row.h(px(64.))
                .p_2()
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
                                .flex()
                                .items_center()
                                .gap_1()
                                .min_w_0()
                                // Spotify pins Liked Songs by default and marks it with a green pin.
                                .when(pinned, |d| d.child(icon("pin", px(12.), theme::green())))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .text_color(theme::subdued())
                                        .child(tile.subtitle.clone()),
                                ),
                        ),
                )
        };

        row.when(is_playing, |d| d.child(icon("volume", px(16.), theme::green())))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(title: &str, sub: &str, route: Route, kind: TileKind) -> Tile {
        Tile { title: title.to_string().into(), subtitle: sub.to_string().into(), image: None, route, kind }
    }

    fn sample() -> Vec<Tile> {
        vec![
            Tile::liked(Some(10)),
            tile("Road Trip", "Playlist • Zed", Route::Playlist("p1".into()), TileKind::Playlist),
            tile("Abbey Road", "1969 • The Beatles", Route::Album("a1".into()), TileKind::Album),
            tile("daft punk", "Artist", Route::Artist("r1".into()), TileKind::Artist),
            tile("Gym", "Playlist • amy", Route::Playlist("p2".into()), TileKind::Playlist),
        ]
    }

    fn titles(v: &[Tile]) -> Vec<String> {
        v.iter().map(|t| t.title.to_string()).collect()
    }

    #[test]
    fn kind_filter_keeps_liked_with_playlists() {
        let out = filter_sort(&sample(), Some(TileKind::Playlist), "", LibSort::RecentlyAdded, &[]);
        assert_eq!(titles(&out), ["Liked Songs", "Road Trip", "Gym"]);
        let out = filter_sort(&sample(), Some(TileKind::Artist), "", LibSort::RecentlyAdded, &[]);
        assert_eq!(titles(&out), ["daft punk"]);
    }

    #[test]
    fn query_matches_title_and_creator_case_insensitively() {
        let out = filter_sort(&sample(), None, "  ROAD ", LibSort::RecentlyAdded, &[]);
        assert_eq!(titles(&out), ["Road Trip", "Abbey Road"]);
        let out = filter_sort(&sample(), None, "beatles", LibSort::RecentlyAdded, &[]);
        assert_eq!(titles(&out), ["Abbey Road"]);
        assert!(filter_sort(&sample(), None, "zzz", LibSort::Recents, &[]).is_empty());
    }

    #[test]
    fn alphabetical_ignores_case() {
        let out = filter_sort(&sample(), None, "", LibSort::Alphabetical, &[]);
        assert_eq!(titles(&out), ["Abbey Road", "daft punk", "Gym", "Liked Songs", "Road Trip"]);
    }

    #[test]
    fn creator_sort_groups_by_owner_then_title() {
        let out = filter_sort(&sample(), None, "", LibSort::Creator, &[]);
        // "" (Liked), amy, daft punk (artist itself), the beatles, zed
        assert_eq!(titles(&out), ["Liked Songs", "Gym", "daft punk", "Abbey Road", "Road Trip"]);
    }

    #[test]
    fn folders_gather_their_playlists() {
        let tiles = vec![
            tile("Liked Songs", "", Route::Liked, TileKind::Liked),
            tile("A", "", Route::Playlist("a".into()), TileKind::Playlist),
            tile("B", "", Route::Playlist("b".into()), TileKind::Playlist),
            tile("C", "", Route::Playlist("c".into()), TileKind::Playlist),
        ];
        let uris: Vec<String> = [
            "spotify:start-group:f1:Road",
            "spotify:playlist:b",
            "spotify:start-group:f2:Inner",
            "spotify:playlist:c",
            "spotify:end-group:f2",
            "spotify:end-group:f1",
            "spotify:start-group:f3:Empty",
            "spotify:end-group:f3",
            "spotify:playlist:a",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let root = crate::spot::parse_rootlist(&uris);
        let top = apply_folders(&tiles, &root, None);
        assert_eq!(titles(&top), ["Liked Songs", "Empty", "A", "Road"]);
        assert_eq!(top[3].subtitle.as_ref(), "2 playlists");
        assert_eq!(titles(&apply_folders(&tiles, &root, Some("f1"))), ["Inner", "B"]);
        assert_eq!(titles(&apply_folders(&tiles, &root, Some("f2"))), ["C"]);
    }

    #[test]
    fn recents_floats_opened_items_stably() {
        let recent = [Route::Artist("r1".into()), Route::Playlist("p2".into())];
        let out = filter_sort(&sample(), None, "", LibSort::Recents, &recent);
        assert_eq!(titles(&out), ["daft punk", "Gym", "Liked Songs", "Road Trip", "Abbey Road"]);
        // Recently Added keeps load order regardless of opens.
        let out = filter_sort(&sample(), None, "", LibSort::RecentlyAdded, &recent);
        assert_eq!(titles(&out), ["Liked Songs", "Road Trip", "Abbey Road", "daft punk", "Gym"]);
    }
}
