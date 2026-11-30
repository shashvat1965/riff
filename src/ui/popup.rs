//! Popover menus behind the player-bar devices button, the page "..." button,
//! the library "+" button and the avatar. Same look as the track context menu
//! (#282828, 4 px radius, 40 px items) and, like it, a deferred + anchored
//! overlay that closes on an outside click and on Escape.

use gpui::{
    AnyElement, Context, Corner, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Point, SharedString, StatefulInteractiveElement, Styled, Window,
    anchored, deferred, div, point, px, rgb,
};

use super::{When, icon};
use super::menu::EnabledStyle;
use crate::api::{Device, Track};
use crate::app::{Load, Root, Route};
use crate::theme;

#[derive(Clone, PartialEq)]
pub enum PopupKind {
    Devices,
    /// The "..." menu of a playlist / album / artist / Liked Songs page.
    Collection(Route),
    Library,
    Account,
}

impl PopupKind {
    /// Which button opens it (a click on that button right after an outside
    /// click dismissed the popup must not reopen it).
    pub fn key(&self) -> &'static str {
        match self {
            PopupKind::Devices => "devices",
            PopupKind::Collection(_) => "collection",
            PopupKind::Library => "library",
            PopupKind::Account => "account",
        }
    }
}

#[derive(Clone)]
pub struct Popup {
    pub kind: PopupKind,
    /// Where the opening click landed (anchors the menus that follow their button).
    pub at: Point<Pixels>,
}

/// Connect devices, refreshed whenever the popover opens and every few seconds
/// in the background (the devices icon turns green while another device plays).
pub struct DevicesUi {
    pub list: Load<Vec<Device>>,
    pub other_active: bool,
}

impl DevicesUi {
    pub fn new() -> Self {
        Self { list: Load::Loading, other_active: false }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Append every track of the page to the queue.
    QueueAll(Route),
    GoToArtist(String),
    CopyLink(String),
    OpenUrl(String),
    NewPlaylist,
    Settings,
    LogOut,
}

pub enum Entry {
    Header(String),
    Item { label: String, enabled: bool, action: Option<Action> },
    Divider,
}

impl Entry {
    fn item(label: &str, action: Action) -> Entry {
        Entry::Item { label: label.into(), enabled: true, action: Some(action) }
    }
    fn disabled(label: &str) -> Entry {
        Entry::Item { label: label.into(), enabled: false, action: None }
    }
}

/// open.spotify.com page of a route, and the noun the menu uses for it.
pub fn spotify_url(route: &Route) -> Option<(String, &'static str)> {
    match route {
        Route::Playlist(id) => Some((format!("https://open.spotify.com/playlist/{id}"), "playlist")),
        Route::Album(id) => Some((format!("https://open.spotify.com/album/{id}"), "album")),
        Route::Artist(id) => Some((format!("https://open.spotify.com/artist/{id}"), "artist")),
        _ => None,
    }
}

pub fn profile_url(user_id: &str) -> String {
    format!("https://open.spotify.com/user/{user_id}")
}

pub const ACCOUNT_URL: &str = "https://www.spotify.com/account/";

/// "My Playlist #N": N counts the user's playlists, skipping names already taken.
pub fn next_playlist_name<'a>(playlist_titles: impl IntoIterator<Item = &'a str>) -> String {
    let titles: Vec<&str> = playlist_titles.into_iter().collect();
    let mut n = titles.len() + 1;
    while titles.contains(&format!("My Playlist #{n}").as_str()) {
        n += 1;
    }
    format!("My Playlist #{n}")
}

/// Menu entries of a "..." button: what the page can do with its tracks.
pub fn collection_entries(route: &Route, artist: Option<&str>, has_tracks: bool) -> Vec<Entry> {
    let mut v = vec![Entry::Item {
        label: "Add to queue".into(),
        enabled: has_tracks,
        action: Some(Action::QueueAll(route.clone())),
    }];
    if let (Route::Album(_), Some(artist)) = (route, artist) {
        v.push(Entry::item("Go to artist", Action::GoToArtist(artist.into())));
    }
    if let Some((url, noun)) = spotify_url(route) {
        v.push(Entry::item(&format!("Copy link to {noun}"), Action::CopyLink(url.clone())));
        v.push(Entry::item("Open in Spotify", Action::OpenUrl(url)));
    }
    v
}

pub fn library_entries() -> Vec<Entry> {
    vec![Entry::item("Create a new playlist", Action::NewPlaylist), Entry::disabled("Create a playlist folder")]
}

pub fn account_entries(name: &str, user_id: Option<&str>) -> Vec<Entry> {
    vec![
        Entry::Header(name.into()),
        Entry::Item {
            label: "Profile".into(),
            enabled: user_id.is_some(),
            action: user_id.map(|id| Action::OpenUrl(profile_url(id))),
        },
        Entry::item("Account", Action::OpenUrl(ACCOUNT_URL.into())),
        Entry::item("Settings", Action::Settings),
        Entry::Divider,
        Entry::item("Log out", Action::LogOut),
    ]
}

fn device_icon(kind: &str) -> &'static str {
    match kind {
        "Computer" => "device_computer",
        "Smartphone" | "Tablet" => "device_phone",
        _ => "device_speaker",
    }
}

impl Root {
    fn popup_entries(&self, kind: &PopupKind) -> Vec<Entry> {
        match kind {
            PopupKind::Library => library_entries(),
            PopupKind::Account => account_entries(&self.me_name(), self.me.as_ref().map(|m| m.id.as_str())),
            PopupKind::Collection(route) => {
                let artist = match route {
                    Route::Album(_) => route.collection_key().and_then(|k| match self.collections.get(&k) {
                        Some(Load::Ready(c)) => c.album_artist.as_ref().map(|(id, _)| id.clone()),
                        _ => None,
                    }),
                    _ => None,
                };
                collection_entries(route, artist.as_deref(), !self.route_tracks(route).is_empty())
            }
            PopupKind::Devices => Vec::new(),
        }
    }

    /// Every track a page lists (an artist page: its popular tracks).
    pub fn route_tracks(&self, route: &Route) -> Vec<Track> {
        match route {
            Route::Artist(id) => match self.artists.get(id) {
                Some(Load::Ready(p)) => p.top.clone(),
                _ => Vec::new(),
            },
            _ => match route.collection_key().and_then(|k| self.collections.get(&k)) {
                Some(Load::Ready(c)) => c.tracks.clone(),
                _ => Vec::new(),
            },
        }
    }

    pub fn render_popup(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let popup = self.popup.clone()?;
        let view = window.viewport_size();
        let (w, h) = (view.width, view.height);
        // Where the panel attaches: devices sit above the player bar's right
        // end, the account menu hangs under the avatar, the rest under their button.
        let (corner, pos, width) = match popup.kind {
            PopupKind::Devices => (Corner::BottomRight, point(w - px(16.), h - px(72. + 8.)), 340.),
            PopupKind::Account => (Corner::TopRight, point(w - px(12.), px(60.)), 240.),
            _ => (Corner::TopLeft, point(popup.at.x - px(20.), popup.at.y + px(20.)), 260.),
        };

        let body = match &popup.kind {
            PopupKind::Devices => self.render_devices(cx),
            kind => {
                let entries = self.popup_entries(kind);
                self.render_entries(entries, cx)
            }
        };

        let panel = div()
            .id("popup-menu")
            .occlude()
            .w(px(width))
            .p_1()
            .rounded(px(4.))
            .bg(rgb(0x282828))
            .text_color(theme::text())
            .shadow_lg()
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss_popup(cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(body);

        Some(
            deferred(anchored().position(pos).anchor(corner).snap_to_window_with_margin(px(8.)).child(panel))
                .with_priority(10)
                .into_any_element(),
        )
    }

    fn render_entries(&mut self, entries: Vec<Entry>, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col();
        for (ix, entry) in entries.into_iter().enumerate() {
            col = col.child(match entry {
                Entry::Divider => div().h(px(1.)).mx_1().my_1().bg(theme::divider()).into_any_element(),
                Entry::Header(text) => div()
                    .h(px(40.))
                    .px_3()
                    .flex()
                    .items_center()
                    .text_size(px(14.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::subdued())
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(SharedString::from(text))
                    .into_any_element(),
                Entry::Item { label, enabled, action } => {
                    let el = div()
                        .id(("popup-item", ix))
                        .h(px(40.))
                        .px_3()
                        .flex()
                        .items_center()
                        .rounded(px(2.))
                        .text_size(px(14.))
                        .when_enabled(enabled)
                        .child(SharedString::from(label));
                    match action.filter(|_| enabled) {
                        Some(action) => el
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_menu(cx);
                                this.run_action(action.clone(), window, cx);
                            }))
                            .into_any_element(),
                        None => el.into_any_element(),
                    }
                }
            });
        }
        col.into_any_element()
    }

    fn render_devices(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let heading = div()
            .px_3()
            .pt_2()
            .pb_2()
            .text_size(px(16.))
            .font_weight(FontWeight::BOLD)
            .child("Connect to a device");
        let note = |text: &str| {
            div().px_3().py_3().text_size(px(14.)).text_color(theme::subdued()).child(SharedString::from(text.to_string()))
        };
        let rows: Vec<AnyElement> = match &self.devices.list {
            Load::Loading => vec![note("Looking for devices…").into_any_element()],
            Load::Failed(_) => vec![note("Couldn't load your devices").into_any_element()],
            Load::Ready(list) if list.is_empty() => vec![note("No devices found").into_any_element()],
            Load::Ready(list) => list
                .iter()
                .enumerate()
                .map(|(ix, d)| {
                    let active = d.is_active;
                    let usable = d.id.is_some();
                    let subtitle = if active {
                        "Current device"
                    } else if d.is_this_device() {
                        "This computer"
                    } else {
                        "Spotify Connect"
                    };
                    let color = if active { theme::green() } else { theme::text() };
                    let dev = d.clone();
                    div()
                        .id(("device", ix))
                        .h(px(56.))
                        .px_3()
                        .gap_3()
                        .flex()
                        .items_center()
                        .rounded(px(2.))
                        .when_enabled(usable)
                        .child(icon(device_icon(&d.kind), px(24.), color))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(color)
                                        .truncate()
                                        .child(SharedString::from(d.name.clone())),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(if active { theme::green() } else { theme::subdued() })
                                        .child(subtitle),
                                ),
                        )
                        .when(active, |row| row.child(icon("equalizer", px(16.), theme::green())))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_menu(cx);
                            this.transfer_to(dev.clone(), cx);
                        }))
                        .into_any_element()
                })
                .collect(),
        };
        div().flex().flex_col().child(heading).children(rows).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|e| match e {
                Entry::Header(t) => format!("[{t}]"),
                Entry::Item { label, enabled: false, .. } => format!("{label} (disabled)"),
                Entry::Item { label, .. } => label.clone(),
                Entry::Divider => "---".into(),
            })
            .collect()
    }

    #[test]
    fn collection_menus_per_page_kind() {
        let album = collection_entries(&Route::Album("a1".into()), Some("ar1"), true);
        assert_eq!(labels(&album), ["Add to queue", "Go to artist", "Copy link to album", "Open in Spotify"]);
        let playlist = collection_entries(&Route::Playlist("p1".into()), None, true);
        assert_eq!(labels(&playlist), ["Add to queue", "Copy link to playlist", "Open in Spotify"]);
        let artist = collection_entries(&Route::Artist("ar1".into()), None, true);
        assert_eq!(labels(&artist), ["Add to queue", "Copy link to artist", "Open in Spotify"]);
        // Liked Songs has no public link.
        assert_eq!(labels(&collection_entries(&Route::Liked, None, true)), ["Add to queue"]);
        // An empty page can't be queued.
        assert_eq!(labels(&collection_entries(&Route::Liked, None, false)), ["Add to queue (disabled)"]);
    }

    #[test]
    fn links_point_at_open_spotify() {
        let entries = collection_entries(&Route::Album("abc".into()), None, true);
        let copy = entries.iter().find_map(|e| match e {
            Entry::Item { action: Some(Action::CopyLink(u)), .. } => Some(u.clone()),
            _ => None,
        });
        assert_eq!(copy.as_deref(), Some("https://open.spotify.com/album/abc"));
        assert_eq!(profile_url("me"), "https://open.spotify.com/user/me");
    }

    #[test]
    fn account_menu_layout() {
        let m = account_entries("Ada", Some("ada1"));
        assert_eq!(labels(&m), ["[Ada]", "Profile", "Account", "Settings", "---", "Log out"]);
        assert!(matches!(&m[1], Entry::Item { action: Some(Action::OpenUrl(u)), .. } if u == "https://open.spotify.com/user/ada1"));
        assert!(matches!(&m[2], Entry::Item { action: Some(Action::OpenUrl(u)), .. } if u == ACCOUNT_URL));
        assert!(matches!(&m[3], Entry::Item { action: Some(Action::Settings), .. }));
        assert!(matches!(&m[5], Entry::Item { action: Some(Action::LogOut), .. }));
        // Before the profile has loaded there is nothing to open.
        assert_eq!(labels(&account_entries("You", None))[1], "Profile (disabled)");
    }

    #[test]
    fn library_menu_folder_is_disabled() {
        assert_eq!(labels(&library_entries()), ["Create a new playlist", "Create a playlist folder (disabled)"]);
    }

    #[test]
    fn playlist_names_count_up_and_skip_taken() {
        assert_eq!(next_playlist_name([]), "My Playlist #1");
        assert_eq!(next_playlist_name(["Gym", "Road Trip"]), "My Playlist #3");
        assert_eq!(next_playlist_name(["My Playlist #3", "Gym"]), "My Playlist #4");
    }
}
