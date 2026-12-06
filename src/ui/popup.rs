//! Every menu in Riff: the track context menu, the page "..." menus, right-
//! clicks on cards and library rows, the library "+" menu, the avatar menu
//! and the devices popover. One look, measured from Spotify's desktop app:
//! #1f1f1f panel, 8 px padding, 32 px items, a 16 px icon column (labels line
//! up at 40 px even without an icon), shortcut hints and filled-triangle
//! submenus on the right, 1 px #363636 dividers. A deferred + anchored overlay
//! that closes on an outside click and on Escape.

use gpui::{
    AnyElement, Context, Corner, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Point, SharedString, StatefulInteractiveElement, Styled, Window,
    anchored, deferred, div, point, px, relative, rgb, rgba,
};

use super::{When, icon};
use super::menu::EnabledStyle;
use crate::api::{Device, Track};
use crate::app::{Load, Root, Route, Tile, TileKind};
use crate::theme;

#[derive(Clone)]
pub enum PopupKind {
    Devices,
    /// The "..." menu of a playlist / album / artist / show / Liked Songs page.
    Collection(Route),
    Library,
    Account,
    /// Right-click (or "...") on a track or episode row.
    Track(Box<Track>),
    /// Right-click on a card, a library row or a search result.
    Item(Box<Tile>),
}

impl PartialEq for PopupKind {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (PopupKind::Collection(a), PopupKind::Collection(b)) => a == b,
            (PopupKind::Track(a), PopupKind::Track(b)) => a.uri == b.uri,
            (PopupKind::Item(a), PopupKind::Item(b)) => a.route == b.route,
            (a, b) => a.key() == b.key(),
        }
    }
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
            PopupKind::Track(_) => "track",
            PopupKind::Item(_) => "item",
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

#[derive(Clone)]
pub enum Action {
    /// Append every track of the page to the queue.
    QueueAll(Route),
    QueueTrack(Box<Track>),
    GoToArtist(String),
    GoTo(Route),
    CopyLink(String),
    OpenUrl(String),
    NewPlaylist,
    /// A new playlist holding these items.
    NewPlaylistWith(Vec<String>),
    /// Add these items (`spotify:track:...`) to one of your playlists.
    AddToPlaylist { playlist: String, uris: Vec<String> },
    /// Add every track of a page to one of your playlists.
    AddPageToPlaylist { playlist: String, page: Route },
    RemoveFromPlaylist { playlist: String, uri: String },
    ToggleLike(String),
    ToggleEpisodeSaved(String),
    /// Add / remove an album or playlist in Your Library.
    ToggleInLibrary(Box<Tile>),
    ToggleFollowArtist(String),
    ToggleFollowShow(String),
    SetPlaylistPublic(String, bool),
    /// Ask, then delete one of your playlists.
    DeletePlaylist { id: String, name: String },
    /// The right panel's Now Playing view (credits live there).
    ShowCredits,
    /// Spotify's radio playlist seeded by a song, artist, album or playlist uri.
    Radio(String),
    Embed { title: String, code: String },
    /// `ignoreinrecs`: Exclude from / Include in your taste profile.
    ToggleExclude(String),
    /// `artistban`: Don't play this artist / allow again.
    ToggleArtistBan(String),
    InviteCollaborators(String),
    EditDetails(String),
    /// Into a folder (by hash), or out of every folder.
    MoveToFolder { playlist: String, folder: Option<String> },
    /// A new folder (holding this playlist).
    NewFolder(Option<String>),
    RenameFolder(String),
    DeleteFolder(String),
    /// Host a Jam; the page's tracks start if nothing is playing.
    StartJam(Option<Route>),
    NewBlend,
    TogglePrivateSession,
    SetOnProfile(String, bool),
    ToggleFollowUser(String),
    Settings,
    LogOut,
}

#[derive(Clone)]
pub struct Item {
    pub label: String,
    pub icon: Option<&'static str>,
    pub enabled: bool,
    pub action: Option<Action>,
    /// Spotify's key hint ("Q", "S", "⌫"); the key runs the item while the menu is open.
    pub shortcut: Option<&'static str>,
    pub sub: Option<Vec<Entry>>,
    /// Opens in the browser: an arrow-out icon at the right.
    pub external: bool,
    /// A checkable item that is on: a green check at the right.
    pub accent: bool,
}

impl Item {
    pub fn new(label: impl Into<String>, action: Action) -> Item {
        Item { label: label.into(), icon: None, enabled: true, action: Some(action), shortcut: None, sub: None, external: false, accent: false }
    }
    /// Something Spotify offers that Riff can't do: shown, greyed out.
    pub fn unavailable(label: impl Into<String>) -> Item {
        Item { label: label.into(), icon: None, enabled: false, action: None, shortcut: None, sub: None, external: false, accent: false }
    }
    pub fn submenu(label: impl Into<String>, entries: Vec<Entry>) -> Item {
        let enabled = !entries.is_empty();
        Item { label: label.into(), icon: None, enabled, action: None, shortcut: None, sub: Some(entries), external: false, accent: false }
    }
    pub fn icon(mut self, name: &'static str) -> Item {
        self.icon = Some(name);
        self
    }
    pub fn key(mut self, k: &'static str) -> Item {
        self.shortcut = Some(k);
        self
    }
    pub fn enabled(mut self, on: bool) -> Item {
        self.enabled = self.enabled && on;
        self
    }
    pub fn external(mut self) -> Item {
        self.external = true;
        self
    }
    pub fn entry(self) -> Entry {
        Entry::Item(self)
    }
}

#[derive(Clone)]
pub enum Entry {
    Header(String),
    Item(Item),
    /// The library "+" menu's big rows: round icon, title, a line of help.
    Rich { icon: &'static str, title: String, subtitle: String, enabled: bool, action: Option<Action> },
    Divider,
}

/// open.spotify.com page of a route, and the noun the menu uses for it.
pub fn spotify_url(route: &Route) -> Option<(String, &'static str)> {
    match route {
        Route::Playlist(id) => Some((format!("https://open.spotify.com/playlist/{id}"), "playlist")),
        Route::Album(id) => Some((format!("https://open.spotify.com/album/{id}"), "album")),
        Route::Artist(id) => Some((format!("https://open.spotify.com/artist/{id}"), "artist")),
        Route::Show(id) => Some((format!("https://open.spotify.com/show/{id}"), "show")),
        Route::Episode(id) => Some((format!("https://open.spotify.com/episode/{id}"), "episode")),
        _ => None,
    }
}

pub fn profile_url(user_id: &str) -> String {
    format!("https://open.spotify.com/user/{user_id}")
}

pub const ACCOUNT_URL: &str = "https://www.spotify.com/account/";
pub const SUPPORT_URL: &str = "https://support.spotify.com/";

/// "My Playlist #N": N counts the user's playlists, skipping names already taken.
pub fn next_playlist_name<'a>(playlist_titles: impl IntoIterator<Item = &'a str>) -> String {
    let titles: Vec<&str> = playlist_titles.into_iter().collect();
    let mut n = titles.len() + 1;
    while titles.contains(&format!("My Playlist #{n}").as_str()) {
        n += 1;
    }
    format!("My Playlist #{n}")
}

/// Share ▸ Copy link / Embed, as Spotify words it per kind.
fn share(route: &Route) -> Entry {
    let Some((url, noun)) = spotify_url(route) else {
        return Item::unavailable("Share").icon("m_share").key("S").entry();
    };
    let copy = match noun {
        "playlist" => "Copy link to playlist".to_string(),
        "artist" => "Copy link to artist".to_string(),
        n => format!("Copy {} Link", capitalise(n)),
    };
    let embed = format!("Embed {noun}");
    let id = url.rsplit('/').next().unwrap_or_default().to_string();
    let code = crate::spot::embed_code(noun, &id);
    Item::submenu(
        "Share",
        vec![
            Item::new(copy, Action::CopyLink(url)).icon("m_link").entry(),
            Item::new(embed.clone(), Action::Embed { title: capitalise(&embed), code }).icon("m_embed").entry(),
        ],
    )
    .icon("m_share")
    .key("S")
    .entry()
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// Add to playlist ▸: New playlist, then your own playlists.
fn playlist_targets(own: &[(String, String)], uris: Option<Vec<String>>, page: Option<Route>, skip: Option<&str>) -> Vec<Entry> {
    let mut v = Vec::new();
    match (&uris, &page) {
        (Some(u), _) => v.push(Item::new("New playlist", Action::NewPlaylistWith(u.clone())).icon("plus").entry()),
        _ => v.push(Item::unavailable("New playlist").icon("plus").entry()),
    }
    if !own.is_empty() {
        v.push(Entry::Divider);
    }
    for (id, name) in own.iter().filter(|(id, _)| Some(id.as_str()) != skip) {
        let action = match (&uris, &page) {
            (Some(u), _) => Action::AddToPlaylist { playlist: id.clone(), uris: u.clone() },
            (None, Some(p)) => Action::AddPageToPlaylist { playlist: id.clone(), page: p.clone() },
            _ => continue,
        };
        v.push(Item::new(name.clone(), action).entry());
    }
    v
}

/// What the menus need to know about you and the item.
pub struct MenuCtx<'a> {
    /// Your playlists you can add to: (id, name).
    pub own: &'a [(String, String)],
    pub liked: bool,
    pub saved: bool,
    pub owned: bool,
    pub public: bool,
    pub has_tracks: bool,
    /// The playlist page the row is on, when it is yours (rows can be removed).
    pub in_own_playlist: Option<String>,
    pub current: bool,
    /// Excluded from your taste profile.
    pub excluded: bool,
    /// An artist you chose not to hear.
    pub banned: bool,
    /// The playlist shows on your profile.
    pub on_profile: bool,
    /// Your folders (hash, name), for Move to folder.
    pub folders: &'a [(String, String)],
    /// The folder the playlist is in.
    pub in_folder: Option<String>,
}

impl<'a> MenuCtx<'a> {
    pub fn new(own: &'a [(String, String)], folders: &'a [(String, String)]) -> Self {
        MenuCtx {
            own,
            liked: false,
            saved: false,
            owned: false,
            public: false,
            has_tracks: false,
            in_own_playlist: None,
            current: false,
            excluded: false,
            banned: false,
            on_profile: false,
            folders,
            in_folder: None,
        }
    }
}

/// Move to folder ▸: Create folder, then your folders.
fn folder_targets(playlist: &str, m: &MenuCtx) -> Vec<Entry> {
    let mut v = vec![Item::new("Create folder", Action::NewFolder(Some(playlist.to_string()))).icon("m_folder").entry()];
    let others: Vec<&(String, String)> = m.folders.iter().filter(|(h, _)| Some(h) != m.in_folder.as_ref()).collect();
    if !others.is_empty() {
        v.push(Entry::Divider);
    }
    for (hash, name) in others {
        v.push(Item::new(name.clone(), Action::MoveToFolder { playlist: playlist.to_string(), folder: Some(hash.clone()) }).entry());
    }
    v
}

fn exclude_item(uri: String, m: &MenuCtx) -> Entry {
    if m.excluded {
        Item::new("Include in your taste profile", Action::ToggleExclude(uri)).icon("m_exclude").entry()
    } else {
        Item::new("Exclude from your taste profile", Action::ToggleExclude(uri)).icon("m_exclude").entry()
    }
}

fn report_item(uri: &str) -> Entry {
    Item::new("Report", Action::OpenUrl(crate::spot::report_url(uri))).icon("m_report").external().entry()
}

/// Move to folder, plus Remove from folders when it's in one.
fn folder_items(playlist: &str, m: &MenuCtx) -> Vec<Entry> {
    let mut v = vec![Item::submenu("Move to folder", folder_targets(playlist, m)).icon("m_folder").entry()];
    if m.in_folder.is_some() {
        v.push(Item::new("Remove from folders", Action::MoveToFolder { playlist: playlist.to_string(), folder: None }).entry());
    }
    v
}

/// A track (or episode) row.
pub fn track_entries(t: &Track, m: &MenuCtx) -> Vec<Entry> {
    let id = t.id.clone().unwrap_or_default();
    if let Some(ep) = &t.episode {
        let show = ep.show_id.clone();
        return vec![
            Item::new("Add to queue", Action::QueueTrack(Box::new(t.clone()))).icon("m_queue_add").key("Q").entry(),
            if m.saved {
                Item::new("Remove from Your Episodes", Action::ToggleEpisodeSaved(id.clone())).icon("check_circle").entry()
            } else {
                Item::new("Save to Your Episodes", Action::ToggleEpisodeSaved(id.clone())).icon("plus_circle").entry()
            },
            Entry::Divider,
            Item::new("Go to show", Action::GoTo(Route::Show(show.clone().unwrap_or_default()))).icon("m_episodes").enabled(show.is_some()).entry(),
            Entry::Divider,
            share(&Route::Episode(id)),
        ];
    }
    let uris = vec![t.uri.clone()];
    let mut v = vec![
        Item::submenu("Add to playlist", playlist_targets(m.own, Some(uris), None, m.in_own_playlist.as_deref())).icon("plus").entry(),
        if m.liked {
            Item::new("Remove from your Liked Songs", Action::ToggleLike(id.clone())).icon("heart_filled").enabled(!id.is_empty()).entry()
        } else {
            Item::new("Save to your Liked Songs", Action::ToggleLike(id.clone())).icon("heart").enabled(!id.is_empty()).entry()
        },
    ];
    if let Some(pl) = &m.in_own_playlist {
        v.push(Item::new("Remove from this playlist", Action::RemoveFromPlaylist { playlist: pl.clone(), uri: t.uri.clone() }).icon("m_trash").entry());
    }
    v.push(Item::new("Add to queue", Action::QueueTrack(Box::new(t.clone()))).icon("m_queue_add").key("Q").entry());
    v.push(Entry::Divider);
    v.push(Item::new("Go to song radio", Action::Radio(t.uri.clone())).icon("m_radio").enabled(t.id.is_some()).entry());
    let artists: Vec<(String, String)> = t.artists.iter().filter_map(|a| Some((a.id.clone()?, a.name.clone()))).collect();
    v.push(match artists.as_slice() {
        [] => Item::unavailable("Go to artist").icon("m_artist").entry(),
        [(a, _)] => Item::new("Go to artist", Action::GoToArtist(a.clone())).icon("m_artist").entry(),
        many => Item::submenu(
            "Go to artist",
            many.iter().map(|(id, name)| Item::new(name.clone(), Action::GoToArtist(id.clone())).entry()).collect(),
        )
        .icon("m_artist")
        .entry(),
    });
    let album = t.album.as_ref().and_then(|a| a.id.clone());
    v.push(match album {
        Some(a) => Item::new("Go to album", Action::GoTo(Route::Album(a))).icon("m_album").entry(),
        None => Item::unavailable("Go to album").icon("m_album").entry(),
    });
    v.push(Item::new("View credits", Action::ShowCredits).icon("m_credits").enabled(m.current).entry());
    v.push(Entry::Divider);
    v.push(match &t.id {
        Some(id) => Item::submenu(
            "Share",
            vec![
                Item::new("Copy Song Link", Action::CopyLink(format!("https://open.spotify.com/track/{id}"))).icon("m_link").entry(),
                Item::new("Embed track", Action::Embed { title: "Embed track".into(), code: crate::spot::embed_code("track", id) })
                    .icon("m_embed")
                    .entry(),
            ],
        )
        .icon("m_share")
        .key("S")
        .entry(),
        None => Item::unavailable("Share").icon("m_share").key("S").entry(),
    });
    v
}

/// A playlist, album, artist, show or Liked Songs: the page's "..." button,
/// or a right-click on its card or library row.
pub fn page_entries(route: &Route, tile: &Tile, m: &MenuCtx) -> Vec<Entry> {
    let queue = Item::new("Add to queue", Action::QueueAll(route.clone())).icon("m_queue_add").key("Q").enabled(m.has_tracks).entry();
    let library = |saved: bool| {
        if saved {
            Item::new("Remove from Your Library", Action::ToggleInLibrary(Box::new(tile.clone()))).icon("check_circle").entry()
        } else {
            Item::new("Add to Your Library", Action::ToggleInLibrary(Box::new(tile.clone()))).icon("plus_circle").entry()
        }
    };
    match route {
        Route::Playlist(id) if m.owned => {
            let uri = format!("spotify:playlist:{id}");
            let mut v = vec![
                queue,
                Item::new("Start a Jam", Action::StartJam(Some(route.clone()))).icon("m_jam").entry(),
                Entry::Divider,
                if m.on_profile {
                    Item::new("Remove from profile", Action::SetOnProfile(id.clone(), false)).icon("m_profile_add").entry()
                } else {
                    Item::new("Add to profile", Action::SetOnProfile(id.clone(), true)).icon("m_profile_add").entry()
                },
                Entry::Divider,
                Item::new("Edit details", Action::EditDetails(id.clone())).icon("m_pencil").entry(),
                Item::new("Delete", Action::DeletePlaylist { id: id.clone(), name: tile.title.to_string() }).icon("m_trash").key("⌫").entry(),
                Item::unavailable("Download").icon("m_download").entry(),
                Entry::Divider,
                Item::new(if m.public { "Make private" } else { "Make public" }, Action::SetPlaylistPublic(id.clone(), !m.public))
                    .icon("m_lock")
                    .entry(),
                Item::new("Invite collaborators", Action::InviteCollaborators(id.clone())).icon("m_collab").entry(),
                exclude_item(uri, m),
            ];
            v.extend(folder_items(id, m));
            v.push(
                Item::submenu("Add to other playlist", playlist_targets(m.own, None, Some(route.clone()), Some(id)))
                    .icon("plus")
                    .enabled(m.has_tracks)
                    .entry(),
            );
            v.push(Entry::Divider);
            v.push(share(route));
            v
        }
        Route::Playlist(id) => {
            let uri = format!("spotify:playlist:{id}");
            let mut v = vec![
                queue,
                Item::new("Start a Jam", Action::StartJam(Some(route.clone()))).icon("m_jam").entry(),
                Entry::Divider,
                library(m.saved),
            ];
            v.push(Item::unavailable("Download").icon("m_download").entry());
            v.push(Entry::Divider);
            v.push(exclude_item(uri.clone(), m));
            v.push(report_item(&uri));
            if m.saved {
                v.extend(folder_items(id, m));
            }
            v.push(
                Item::submenu("Add to other playlist", playlist_targets(m.own, None, Some(route.clone()), Some(id)))
                    .icon("plus")
                    .enabled(m.has_tracks)
                    .entry(),
            );
            v.push(Entry::Divider);
            v.push(share(route));
            v
        }
        Route::Album(id) => {
            vec![
                queue,
                Item::new("Go to album radio", Action::Radio(format!("spotify:album:{id}"))).icon("m_radio").entry(),
                Entry::Divider,
                library(m.saved),
                Item::unavailable("Download").icon("m_download").entry(),
                Item::submenu("Add to playlist", playlist_targets(m.own, None, Some(route.clone()), None)).icon("plus").enabled(m.has_tracks).entry(),
                Entry::Divider,
                share(route),
            ]
        }
        Route::Artist(id) => vec![
            if m.saved {
                Item::new("Unfollow", Action::ToggleFollowArtist(id.clone())).icon("m_unfollow").entry()
            } else {
                Item::new("Follow", Action::ToggleFollowArtist(id.clone())).icon("m_follow").entry()
            },
            if m.banned {
                Item::new("Allow playing this artist", Action::ToggleArtistBan(format!("spotify:artist:{id}"))).icon("m_block").entry()
            } else {
                Item::new("Don't play this artist", Action::ToggleArtistBan(format!("spotify:artist:{id}"))).icon("m_block").entry()
            },
            Item::new("Go to artist radio", Action::Radio(format!("spotify:artist:{id}"))).icon("m_radio").entry(),
            report_item(&format!("spotify:artist:{id}")),
            Entry::Divider,
            share(route),
        ],
        Route::Show(id) => vec![
            if m.saved {
                Item::new("Unfollow", Action::ToggleFollowShow(id.clone())).icon("check_circle").entry()
            } else {
                Item::new("Follow", Action::ToggleFollowShow(id.clone())).icon("plus_circle").entry()
            },
            Entry::Divider,
            share(route),
        ],
        Route::Liked | Route::Episodes => vec![queue, Item::unavailable("Download").icon("m_download").entry()],
        Route::Browse(uri) if uri.starts_with("spotify:user:") => {
            let id = uri.trim_start_matches("spotify:user:").to_string();
            vec![
                if m.saved {
                    Item::new("Unfollow", Action::ToggleFollowUser(id.clone())).icon("m_unfollow").entry()
                } else {
                    Item::new("Follow", Action::ToggleFollowUser(id.clone())).icon("m_follow").entry()
                },
                report_item(uri),
                Entry::Divider,
                Item::submenu(
                    "Share",
                    vec![Item::new("Copy link to profile", Action::CopyLink(profile_url(&id))).icon("m_link").entry()],
                )
                .icon("m_share")
                .key("S")
                .entry(),
            ]
        }
        Route::Folder(hash) => vec![
            Item::new("Rename", Action::RenameFolder(hash.clone())).icon("m_pencil").entry(),
            Item::new("Delete", Action::DeleteFolder(hash.clone())).icon("m_trash").key("⌫").entry(),
            Entry::Divider,
            Item::new("Create folder", Action::NewFolder(None)).icon("m_folder").entry(),
        ],
        _ => Vec::new(),
    }
}

/// The library "+" button: Spotify's Create menu.
pub fn library_entries() -> Vec<Entry> {
    vec![
        Entry::Rich {
            icon: "m_playlist",
            title: "Playlist".into(),
            subtitle: "Create a playlist with songs or episodes".into(),
            enabled: true,
            action: Some(Action::NewPlaylist),
        },
        Entry::Rich {
            icon: "m_blend",
            title: "Blend".into(),
            subtitle: "Combine tastes in a shared playlist with friends".into(),
            enabled: true,
            action: Some(Action::NewBlend),
        },
        Entry::Rich {
            icon: "m_folder",
            title: "Folder".into(),
            subtitle: "Organize your playlists".into(),
            enabled: true,
            action: Some(Action::NewFolder(None)),
        },
    ]
}

/// The avatar menu, as in Spotify's desktop app.
pub fn account_entries(user_id: Option<&str>, private_session: bool) -> Vec<Entry> {
    vec![
        Item::new("Account", Action::OpenUrl(ACCOUNT_URL.into())).external().entry(),
        Item { enabled: user_id.is_some(), ..Item::new("Profile", Action::OpenUrl(profile_url(user_id.unwrap_or_default()))) }.entry(),
        Item::new("Support", Action::OpenUrl(SUPPORT_URL.into())).external().entry(),
        // A green check at the right while it's on, as Spotify's menu shows.
        Item { accent: private_session, ..Item::new("Private session", Action::TogglePrivateSession) }.entry(),
        Item::new("Settings", Action::Settings).entry(),
        Entry::Divider,
        Item::new("Log out", Action::LogOut).entry(),
    ]
}

/// The item a shortcut key runs, searching submenus too.
pub fn shortcut_action(entries: &[Entry], key: &str) -> Option<Option<Action>> {
    let want = match key {
        "backspace" | "delete" => "⌫".to_string(),
        k => k.to_uppercase(),
    };
    for e in entries {
        if let Entry::Item(it) = e {
            if it.shortcut == Some(want.as_str()) && it.enabled {
                // Share's key opens nothing to run directly: copy the link.
                if let Some(sub) = &it.sub {
                    return Some(sub.iter().find_map(|s| match s {
                        Entry::Item(Item { action: Some(a @ Action::CopyLink(_)), .. }) => Some(a.clone()),
                        _ => None,
                    }));
                }
                return Some(it.action.clone());
            }
        }
    }
    None
}

fn device_icon(kind: &str) -> &'static str {
    match kind {
        "Computer" => "device_computer",
        "Smartphone" | "Tablet" => "device_phone",
        _ => "device_speaker",
    }
}

const PANEL: u32 = 0x1f1f1f;
const HOVER: u32 = 0x2a2a2a;
const DIVIDER: u32 = 0x363636;
const MENU_W: f32 = 260.;

impl Root {
    /// Your playlists, for "Add to playlist" (owned or collaborative).
    pub fn own_playlists(&self) -> Vec<(String, String)> {
        let me = self.me.as_ref().map(|m| m.id.as_str());
        self.my_playlists
            .iter()
            .filter(|p| Some(p.owner.id.as_str()) == me || p.collaborative)
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect()
    }

    pub fn owns_playlist(&self, id: &str) -> bool {
        let me = self.me.as_ref().map(|m| m.id.as_str());
        self.my_playlists.iter().any(|p| p.id == id && Some(p.owner.id.as_str()) == me)
    }

    fn playlist_public(&self, id: &str) -> bool {
        self.my_playlists.iter().find(|p| p.id == id).and_then(|p| p.public).unwrap_or(false)
    }

    fn page_tile(&self, route: &Route) -> Tile {
        if let Load::Ready(tiles) = &self.library {
            if let Some(t) = tiles.iter().find(|t| &t.route == route) {
                return t.clone();
            }
        }
        if let Some(Load::Ready(c)) = route.collection_key().and_then(|k| self.collections.get(&k)) {
            return Tile {
                title: c.title.clone(),
                subtitle: c.owner_line.clone(),
                image: c.image.clone(),
                route: route.clone(),
                kind: if matches!(route, Route::Album(_)) { TileKind::Album } else { TileKind::Playlist },
            };
        }
        Tile { title: "".into(), subtitle: "".into(), image: None, route: route.clone(), kind: TileKind::Playlist }
    }

    fn page_ctx_entries(&self, route: &Route, tile: &Tile) -> Vec<Entry> {
        let own = self.own_playlists();
        let (owned, public) = match route {
            Route::Playlist(id) => (self.owns_playlist(id), self.playlist_public(id)),
            _ => (false, false),
        };
        let saved = match route {
            Route::Artist(id) => self.following.get(id).copied().flatten().unwrap_or(false),
            Route::Show(id) => self.follows_show(id),
            r => self.in_library(r),
        };
        let has_tracks = match route {
            Route::Album(_) | Route::Playlist(_) | Route::Liked | Route::Show(_) | Route::Episodes | Route::Artist(_) => {
                !self.route_tracks(route).is_empty() || !self.collections.contains_key(&route.collection_key().unwrap_or_default())
            }
            _ => false,
        };
        let folders = self.folder_list();
        let mut m = MenuCtx::new(&own, &folders);
        m.saved = saved;
        m.owned = owned;
        m.public = public;
        m.has_tracks = has_tracks;
        match route {
            Route::Playlist(id) => {
                m.excluded = self.excluded.get(&format!("spotify:playlist:{id}")).copied().unwrap_or(false);
                m.on_profile = self.rootlist.as_ref().is_some_and(|r| r.published.contains(id));
                m.in_folder = self.rootlist.as_ref().and_then(|r| r.folder_of(id)).map(|f| f.hash.clone());
            }
            Route::Artist(id) => m.banned = self.banned.get(&format!("spotify:artist:{id}")).copied().unwrap_or(false),
            Route::Browse(uri) if uri.starts_with("spotify:user:") => {
                m.saved = self.following_users.get(uri.trim_start_matches("spotify:user:")).copied().unwrap_or(false)
            }
            _ => {}
        }
        page_entries(route, tile, &m)
    }

    /// Your folders, outermost first: (hash, name).
    pub fn folder_list(&self) -> Vec<(String, String)> {
        self.rootlist.as_ref().map(|r| r.folders.iter().map(|f| (f.hash.clone(), f.name.clone())).collect()).unwrap_or_default()
    }

    pub fn popup_entries(&self, kind: &PopupKind) -> Vec<Entry> {
        match kind {
            PopupKind::Library => library_entries(),
            PopupKind::Account => account_entries(self.me.as_ref().map(|m| m.id.as_str()), self.private_session),
            PopupKind::Collection(route) => {
                let tile = self.page_tile(route);
                self.page_ctx_entries(route, &tile)
            }
            PopupKind::Item(tile) => self.page_ctx_entries(&tile.route, tile),
            PopupKind::Track(t) => {
                let own = self.own_playlists();
                let in_own_playlist = match self.route() {
                    Route::Playlist(id) if self.owns_playlist(id) => Some(id.clone()),
                    _ => None,
                };
                let saved = t.id.as_ref().is_some_and(|id| self.saved_episode_ids.contains(id));
                let current = self.playback.current().is_some_and(|c| c.uri == t.uri);
                let mut m = MenuCtx::new(&own, &[]);
                m.liked = self.is_liked(t);
                m.saved = saved;
                m.has_tracks = true;
                m.in_own_playlist = in_own_playlist;
                m.current = current;
                track_entries(t, &m)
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

    /// A key pressed while a menu is open: run the item it is the hint for.
    pub fn popup_shortcut(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.popup.clone() else { return false };
        let entries = self.popup_entries(&p.kind);
        match shortcut_action(&entries, key) {
            Some(action) => {
                self.close_menu(cx);
                if let Some(a) = action {
                    self.run_action(a, window, cx);
                }
                true
            }
            None => false,
        }
    }

    pub fn render_popup(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let popup = self.popup.clone()?;
        let view = window.viewport_size();
        let (w, h) = (view.width, view.height);
        // Where the panel attaches: devices sit above the player bar's right
        // end, the account menu hangs under the avatar, the "+" menu under its
        // button, context menus at the click.
        let (corner, pos, width) = match popup.kind {
            PopupKind::Devices => (Corner::BottomRight, point(w - px(16.), h - px(72. + 8.)), Some(340.)),
            PopupKind::Account => (Corner::TopRight, point(w - px(12.), px(60.)), None),
            PopupKind::Library => (Corner::TopLeft, point(popup.at.x - px(20.), popup.at.y + px(20.)), Some(320.)),
            PopupKind::Collection(_) => (Corner::TopLeft, point(popup.at.x - px(20.), popup.at.y + px(20.)), None),
            _ => (Corner::TopLeft, popup.at, None),
        };
        // Submenus open to the right unless that would leave the window.
        let sub_left = f32::from(pos.x) + 2. * MENU_W + 16. > f32::from(w);

        let body = match &popup.kind {
            PopupKind::Devices => self.render_devices(cx),
            kind => {
                let entries = self.popup_entries(kind);
                self.render_entries(entries, sub_left, cx)
            }
        };

        let panel = menu_panel("popup-menu", width)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss_popup(cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(body);

        Some(
            deferred(anchored().position(pos).anchor(corner).snap_to_window_with_margin(px(8.)).child(panel))
                .with_priority(10)
                .into_any_element(),
        )
    }

    fn render_entries(&mut self, entries: Vec<Entry>, sub_left: bool, cx: &mut Context<Self>) -> AnyElement {
        let any_icon = entries.iter().any(|e| matches!(e, Entry::Item(Item { icon: Some(_), .. })));
        let open_sub = self.popup_sub;
        let mut col = div().flex().flex_col();
        for (ix, entry) in entries.into_iter().enumerate() {
            col = col.child(match entry {
                Entry::Divider => div().h(px(1.)).mx_2().my_2().flex_none().bg(rgb(DIVIDER)).into_any_element(),
                Entry::Header(text) => div()
                    .h(px(32.))
                    .px_3()
                    .flex()
                    .items_center()
                    .text_size(px(14.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme::subdued())
                    .whitespace_nowrap()
                    .child(SharedString::from(text))
                    .into_any_element(),
                Entry::Rich { icon: name, title, subtitle, enabled, action } => {
                    let row = div()
                        .id(("popup-rich", ix))
                        .p_2()
                        .gap_3()
                        .flex()
                        .items_center()
                        .rounded(px(4.))
                        .when_else(enabled, |d| d.cursor_pointer().hover(|s| s.bg(rgb(HOVER))), |d| d.opacity(0.4))
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            if *hovered && this.popup_sub.is_some() {
                                this.popup_sub = None;
                                cx.notify();
                            }
                        }))
                        .child(
                            div()
                                .size(px(48.))
                                .flex_none()
                                .rounded_full()
                                .bg(rgb(0x333333))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(name, px(24.), theme::text())),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).child(SharedString::from(title)))
                                .child(div().text_size(px(14.)).text_color(theme::subdued()).child(SharedString::from(subtitle))),
                        );
                    match action.filter(|_| enabled) {
                        Some(a) => row
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_menu(cx);
                                this.run_action(a.clone(), window, cx);
                            }))
                            .into_any_element(),
                        None => row.into_any_element(),
                    }
                }
                Entry::Item(it) => {
                    let has_sub = it.sub.is_some();
                    let sub_open = has_sub && open_sub == Some(ix) && it.enabled;
                    let fg = if it.enabled { theme::text() } else { rgba(0xffffff66) };
                    let icon_fg = if it.enabled { theme::subdued() } else { rgba(0xffffff66) };
                    let mut row = div()
                        .id(("popup-item", ix))
                        .relative()
                        .h(px(32.))
                        .pl_3()
                        .pr_2()
                        .gap_3()
                        .flex()
                        .items_center()
                        .rounded(px(2.))
                        .text_size(px(14.))
                        .text_color(fg)
                        .when(it.enabled, |d| d.cursor_pointer().hover(|s| s.bg(rgb(HOVER))))
                        .when(sub_open, |d| d.bg(rgb(HOVER)))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if !*hovered {
                                return;
                            }
                            let want = has_sub.then_some(ix);
                            if this.popup_sub != want {
                                this.popup_sub = want;
                                cx.notify();
                            }
                        }));
                    if any_icon {
                        row = row.child(
                            div()
                                .size(px(16.))
                                .flex_none()
                                .children(it.icon.map(|n| icon(n, px(16.), if it.icon == Some("heart_filled") { theme::green().into() } else { icon_fg }))),
                        );
                    }
                    row = row
                        .child(div().flex_1().min_w_0().pr_4().whitespace_nowrap().child(SharedString::from(it.label.clone())))
                        .children(it.shortcut.map(|k| {
                            if k == "⌫" {
                                icon("m_backspace", px(16.), rgba(0xffffff8c)).into_any_element()
                            } else {
                                div().text_size(px(14.)).text_color(rgba(0xffffff8c)).child(k).into_any_element()
                            }
                        }))
                        .when(it.external, |d| d.child(icon("m_external", px(16.), icon_fg)))
                        .when(it.accent, |d| d.child(icon("check", px(16.), theme::green())))
                        .when(has_sub, |d| d.child(icon("m_submenu", px(16.), if it.enabled { theme::text().into() } else { icon_fg })));
                    if sub_open {
                        let sub = it.sub.clone().unwrap_or_default();
                        let inner = self.render_entries(sub, sub_left, cx);
                        row = row.child(
                            div()
                                .absolute()
                                .top(px(-8.))
                                .when_else(sub_left, |d| d.right(relative(1.)).pr_2(), |d| d.left(relative(1.)).pl_2())
                                .child(
                                    menu_panel("popup-submenu", None)
                                        .max_h(px(480.))
                                        .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                                        .child(inner),
                                ),
                        );
                    }
                    match it.action.filter(|_| it.enabled) {
                        Some(action) => row
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_menu(cx);
                                this.run_action(action.clone(), window, cx);
                            }))
                            .into_any_element(),
                        None => row.into_any_element(),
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

impl Root {
    /// Spotify's "Delete from Your Library?" dialog: a white card over a dim backdrop.
    pub fn render_confirm_delete(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (id, name) = self.confirm_delete.clone()?;
        let card = div()
            .id("confirm-delete")
            .occlude()
            .w(px(420.))
            .p_8()
            .rounded(px(8.))
            .bg(gpui::white())
            .text_color(gpui::black())
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_size(px(24.)).line_height(px(29.)).font_weight(FontWeight::BOLD).child("Delete from Your Library?"))
            .child(
                div()
                    .text_size(px(14.))
                    .flex()
                    .flex_wrap()
                    .child("This will delete\u{a0}")
                    .child(div().font_weight(FontWeight::BOLD).child(SharedString::from(name)))
                    .child("\u{a0}from Your Library."),
            )
            .child(
                div()
                    .pt_6()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("confirm-cancel")
                            .h(px(48.))
                            .px_8()
                            .flex()
                            .items_center()
                            .rounded_full()
                            .cursor_pointer()
                            .text_size(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .hover(|s| s.bg(rgba(0x0000000f)))
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_delete = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("confirm-ok")
                            .h(px(48.))
                            .px_8()
                            .flex()
                            .items_center()
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme::green())
                            .hover(|s| s.bg(theme::green_hover()))
                            .text_size(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .child("Delete")
                            .on_click(cx.listener(move |this, _, window, cx| this.delete_playlist(id.clone(), window, cx))),
                    ),
            );
        Some(
            deferred(
                div()
                    .id("confirm-backdrop")
                    .occlude()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba(0x000000b3))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_delete = None;
                        cx.notify();
                    }))
                    .child(card.on_click(|_, _, cx| cx.stop_propagation())),
            )
            .with_priority(20)
            .into_any_element(),
        )
    }
}

/// The menu card: #1f1f1f, 8 px padding, 6 px corners, a soft drop shadow.
fn menu_panel(id: &'static str, width: Option<f32>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .occlude()
        .when_else(width.is_some(), |d| d.w(px(width.unwrap_or(MENU_W))), |d| d.min_w(px(160.)).max_w(px(350.)))
        .p_2()
        .rounded(px(6.))
        .bg(rgb(PANEL))
        .text_color(theme::text())
        .shadow(vec![gpui::BoxShadow {
            color: gpui::hsla(0., 0., 0., 0.5),
            offset: point(px(0.), px(16.)),
            blur_radius: px(24.),
            spread_radius: px(0.),
        }])
        .flex()
        .flex_col()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|e| match e {
                Entry::Header(t) => format!("[{t}]"),
                Entry::Item(Item { label, sub: Some(_), enabled: true, .. }) => format!("{label} >"),
                Entry::Item(Item { label, enabled: false, .. }) => format!("{label} (disabled)"),
                Entry::Item(Item { label, .. }) => label.clone(),
                Entry::Rich { title, .. } => format!("{{{title}}}"),
                Entry::Divider => "---".into(),
            })
            .collect()
    }

    fn ctx<'a>(own: &'a [(String, String)]) -> MenuCtx<'a> {
        MenuCtx { has_tracks: true, ..MenuCtx::new(own, &[]) }
    }

    fn tile(route: Route) -> Tile {
        Tile { title: "Mix".into(), subtitle: "".into(), image: None, route, kind: TileKind::Playlist }
    }

    #[test]
    fn own_playlist_menu_matches_spotify() {
        let own = vec![("p1".to_string(), "Mix".to_string()), ("p2".to_string(), "Gym".to_string())];
        let r = Route::Playlist("p1".into());
        let m = MenuCtx { owned: true, public: true, ..ctx(&own) };
        assert_eq!(
            labels(&page_entries(&r, &tile(r.clone()), &m)),
            [
                "Add to queue", "Start a Jam", "---", "Add to profile", "---",
                "Edit details", "Delete", "Download (disabled)", "---", "Make private",
                "Invite collaborators", "Exclude from your taste profile",
                "Move to folder >", "Add to other playlist >", "---", "Share >",
            ]
        );
    }

    #[test]
    fn track_menu_matches_spotify() {
        let t: Track = serde_json::from_value(serde_json::json!({
            "id": "t1", "uri": "spotify:track:t1", "name": "Song", "duration_ms": 1,
            "artists": [{"id": "a1", "name": "A"}, {"id": "a2", "name": "B"}],
            "album": {"id": "al1", "name": "Al", "images": []}
        }))
        .unwrap();
        let own = vec![("p1".to_string(), "Mix".to_string())];
        assert_eq!(
            labels(&track_entries(&t, &ctx(&own))),
            [
                "Add to playlist >", "Save to your Liked Songs", "Add to queue", "---",
                "Go to song radio", "Go to artist >", "Go to album", "View credits (disabled)", "---", "Share >",
            ]
        );
        let m = MenuCtx { in_own_playlist: Some("p1".into()), liked: true, ..ctx(&own) };
        let l = labels(&track_entries(&t, &m));
        assert_eq!(l[1], "Remove from your Liked Songs");
        assert_eq!(l[2], "Remove from this playlist");
    }

    #[test]
    fn shortcuts_run_their_items() {
        let r = Route::Album("abc".into());
        let entries = page_entries(&r, &tile(r.clone()), &ctx(&[]));
        assert!(matches!(shortcut_action(&entries, "q"), Some(Some(Action::QueueAll(_)))));
        assert!(matches!(shortcut_action(&entries, "s"), Some(Some(Action::CopyLink(u))) if u == "https://open.spotify.com/album/abc"));
        assert!(shortcut_action(&entries, "x").is_none());
    }

    #[test]
    fn account_menu_layout() {
        let m = account_entries(Some("ada1"), false);
        assert_eq!(labels(&m), ["Account", "Profile", "Support", "Private session", "Settings", "---", "Log out"]);
        assert!(matches!(&account_entries(None, true)[3], Entry::Item(Item { accent: true, .. })));
        assert!(matches!(&m[1], Entry::Item(Item { action: Some(Action::OpenUrl(u)), .. }) if u == "https://open.spotify.com/user/ada1"));
        assert_eq!(labels(&account_entries(None, false))[1], "Profile (disabled)");
    }

    #[test]
    fn move_to_folder_lists_other_folders() {
        let folders = vec![("f1".to_string(), "Road".to_string()), ("f2".to_string(), "Gym".to_string())];
        let r = Route::Playlist("p1".into());
        let m = MenuCtx { owned: true, in_folder: Some("f1".into()), ..MenuCtx::new(&[], &folders) };
        let entries = page_entries(&r, &tile(r.clone()), &m);
        let mv = entries.iter().find_map(|e| match e {
            Entry::Item(Item { label, sub: Some(sub), .. }) if label == "Move to folder" => Some(labels(sub)),
            _ => None,
        });
        assert_eq!(mv.unwrap(), ["Create folder", "---", "Gym"]);
        assert!(labels(&entries).contains(&"Remove from folders".to_string()));
    }

    #[test]
    fn library_menu_is_spotifys_create_menu() {
        assert_eq!(labels(&library_entries()), ["{Playlist}", "{Blend}", "{Folder}"]);
    }

    #[test]
    fn playlist_names_count_up_and_skip_taken() {
        assert_eq!(next_playlist_name([]), "My Playlist #1");
        assert_eq!(next_playlist_name(["Gym", "Road Trip"]), "My Playlist #3");
        assert_eq!(next_playlist_name(["My Playlist #3", "Gym"]), "My Playlist #4");
    }
}
