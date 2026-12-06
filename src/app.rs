//! Root view state: navigation, loaded data, and the playback queue.
//! Rendering lives in `ui/`.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, 
    App, Bounds, Context, Entity, FocusHandle, ListAlignment, ListState, Pixels,
    ScrollHandle, SharedString, Task, Window, px,
};
use librespot_playback::player::PlayerEvent;
use rand::seq::SliceRandom;

use crate::api::{Album, Api, Artist, Playlist, SearchResults, Show, Track, User, pick_image};
use crate::engine::Engine;
use crate::images::Images;
use crate::rt;
use crate::ui::{LibraryUi, SearchUi};

mod glue;
pub use glue::route_key as route_key_pub;

mod popups;
mod extras;

mod settings;

mod script;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    Home,
    /// Search, with the query its results are for ("" is Browse all). Like
    /// Spotify's /search/<query> URL: typing updates this entry in place, so
    /// Back returns to the last query, not every keystroke.
    Search(String),
    Liked,
    Playlist(String),
    Album(String),
    Artist(String),
    /// A podcast and its episodes.
    Show(String),
    /// One podcast episode.
    Episode(String),
    /// "Your Episodes": saved podcast episodes.
    Episodes,
    /// A Browse category page (`spotify:page:...`): shelves of playlists.
    Browse(String),
    /// "Show all" grid. Keys: recent, top-artists, playlists, albums,
    /// on-repeat, disco:<artist id>, related:<artist id>.
    Section(String),
    /// A folder of playlists in Your Library (its rootlist hash).
    Folder(String),
}

impl Route {
    /// Key for routes that are a playable list of tracks.
    pub fn collection_key(&self) -> Option<String> {
        match self {
            Route::Liked => Some("liked".into()),
            Route::Playlist(id) => Some(format!("playlist:{id}")),
            Route::Album(id) => Some(format!("album:{id}")),
            Route::Show(id) => Some(format!("show:{id}")),
            Route::Episodes => Some("episodes".into()),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TileKind {
    Liked,
    Playlist,
    Album,
    Artist,
    Show,
    Episode,
    /// A Browse category (sub-category tiles on a category page).
    Page,
    /// A user's profile (search's "Profiles"); opens on the web.
    Profile,
    /// A folder of playlists in Your Library.
    Folder,
}

#[derive(Clone)]
pub struct Tile {
    pub title: SharedString,
    pub subtitle: SharedString,
    pub image: Option<String>,
    pub route: Route,
    pub kind: TileKind,
}

impl Tile {
    pub fn playlist(p: &Playlist) -> Self {
        let owner = p.owner.display_name.clone().unwrap_or_else(|| p.owner.id.clone());
        Tile {
            title: p.name.clone().into(),
            subtitle: format!("Playlist • {owner}").into(),
            image: p.image(300),
            route: Route::Playlist(p.id.clone()),
            kind: TileKind::Playlist,
        }
    }
    /// A Spotify-made playlist (Daily Mix, ...): its description underneath,
    /// like the official app, since the owner is always Spotify.
    pub fn mix(p: &Playlist) -> Self {
        let desc = p.description.as_deref().map(strip_html).unwrap_or_default().trim().to_string();
        Tile {
            subtitle: if desc.is_empty() { "By Spotify".into() } else { desc.into() },
            ..Tile::playlist(p)
        }
    }
    pub fn album(a: &Album) -> Self {
        let artist = a.artists.first().map(|a| a.name.clone()).unwrap_or_default();
        let year = a.release_date.as_deref().map(|d| d.get(..4).unwrap_or(d)).unwrap_or("");
        Tile {
            title: a.name.clone().into(),
            subtitle: format!("{year} • {artist}").trim_start_matches(" • ").to_string().into(),
            image: pick_image(&a.images, 300),
            route: Route::Album(a.id.clone()),
            kind: TileKind::Album,
        }
    }
    pub fn artist(a: &Artist) -> Self {
        Tile {
            title: a.name.clone().into(),
            subtitle: "Artist".into(),
            image: pick_image(&a.images, 300),
            route: Route::Artist(a.id.clone()),
            kind: TileKind::Artist,
        }
    }
    pub fn show(s: &Show) -> Self {
        Tile {
            title: s.name.clone().into(),
            subtitle: if s.publisher.is_empty() { "Podcast".into() } else { format!("Podcast • {}", s.publisher).into() },
            image: s.image(300),
            route: Route::Show(s.id.clone()),
            kind: TileKind::Show,
        }
    }
    /// An audiobook card: its authors underneath, as in Spotify's search.
    pub fn audiobook(s: &Show) -> Self {
        Tile { subtitle: s.publisher.clone().into(), ..Tile::show(s) }
    }
    /// An episode card: date and length underneath, as on Spotify's Home.
    pub fn episode(t: &Track) -> Option<Self> {
        let ep = t.episode.as_ref()?;
        let date = ep.release_date.as_deref().map(fmt_date).unwrap_or_default();
        Some(Tile {
            title: t.name.clone().into(),
            subtitle: format!("{date} • {}", fmt_episode_len(t.duration_ms)).trim_start_matches(" • ").to_string().into(),
            image: t.image(300),
            route: Route::Episode(t.id.clone()?),
            kind: TileKind::Episode,
        })
    }
    pub fn browse(t: &crate::pathfinder::BrowseTile) -> Self {
        Tile {
            title: t.title.clone().into(),
            subtitle: "".into(),
            image: t.image.clone(),
            route: Route::Browse(t.uri.clone()),
            kind: TileKind::Page,
        }
    }
    /// A search-result profile: round photo, "Profile" underneath. Riff has
    /// no profile page, so its route is the `spotify:user:` URI as a browse
    /// key and a click opens it on the web.
    pub fn profile(u: &crate::api::User) -> Self {
        Tile {
            title: u.display_name.clone().unwrap_or_else(|| u.id.clone()).into(),
            subtitle: "Profile".into(),
            image: pick_image(&u.images, 300),
            route: Route::Browse(format!("spotify:user:{}", u.id)),
            kind: TileKind::Profile,
        }
    }
    pub fn from_card(c: &crate::pathfinder::Card) -> Option<Self> {
        use crate::pathfinder::Card;
        Some(match c {
            Card::Playlist(p) => Tile::mix(p),
            Card::Album(a) => Tile::album(a),
            Card::Artist(a) => Tile::artist(a),
            Card::Show(s) => Tile::show(s),
            Card::Episode(t) => return Tile::episode(t),
            Card::Page(t) => Tile::browse(t),
        })
    }
    pub fn your_episodes(count: Option<usize>) -> Self {
        Tile {
            title: "Your Episodes".into(),
            subtitle: match count {
                Some(n) => format!("Saved & downloaded episodes • {n}").into(),
                None => "Saved & downloaded episodes".into(),
            },
            image: None,
            route: Route::Episodes,
            kind: TileKind::Show,
        }
    }
    pub fn folder(hash: &str, name: &str, count: usize) -> Self {
        Tile {
            title: name.to_string().into(),
            subtitle: match count {
                1 => "1 playlist".into(),
                n => format!("{n} playlists").into(),
            },
            image: None,
            route: Route::Folder(hash.to_string()),
            kind: TileKind::Folder,
        }
    }

    pub fn liked(count: Option<usize>) -> Self {
        Tile {
            title: "Liked Songs".into(),
            subtitle: match count {
                Some(n) => format!("Playlist • {n} songs").into(),
                None => "Playlist".into(),
            },
            image: None,
            route: Route::Liked,
            kind: TileKind::Liked,
        }
    }
}

pub struct Collection {
    pub route: Route,
    pub kind_label: SharedString,
    pub title: SharedString,
    pub description: Option<SharedString>,
    pub owner_line: SharedString,
    pub image: Option<String>,
    pub tracks: Vec<Track>,
    pub show_album_column: bool,
    pub list: ListState,
    /// Albums: the (first) artist, shown with an avatar in the header.
    pub album_artist: Option<(String, String)>,
    pub avatar: Option<String>,
    /// Footer lines under the track list (release date, copyrights).
    pub footer: Vec<String>,
    pub more_by: Vec<Tile>,
    pub year: Option<String>,
    /// Set on a show page.
    pub show: Option<Show>,
}

impl Collection {
    pub fn total_ms(&self) -> u64 {
        self.tracks.iter().map(|t| t.duration_ms).sum()
    }
}

pub struct ArtistPage {
    pub artist: Artist,
    pub top: Vec<Track>,
    pub albums: Vec<Album>,
    pub related: Vec<Artist>,
    /// What only Spotify's own API has (monthly listeners, play counts,
    /// concerts, ...). None when the page came from the Web API instead.
    pub info: Option<crate::pathfinder::ArtistOverview>,
}

impl ArtistPage {
    fn from_overview(o: crate::pathfinder::ArtistOverview) -> Self {
        ArtistPage {
            artist: o.artist.clone(),
            top: o.top.clone(),
            albums: dedupe_albums(o.albums.clone()),
            related: o.related.clone(),
            info: Some(o),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum DiscoFilter {
    #[default]
    Popular,
    Albums,
    Singles,
    Compilations,
}

/// Per-artist-page UI state: scroll position, "Popular" expansion, filter chip.
#[derive(Default)]
pub struct ArtistUi {
    pub scroll: ScrollHandle,
    pub expanded: bool,
    pub filter: DiscoFilter,
}

pub struct HomeData {
    pub shortcuts: Vec<Tile>,
    pub recent: Vec<Tile>,
    pub top_artists: Vec<Tile>,
    pub top_tracks: Vec<Track>,
    pub your_playlists: Vec<Tile>,
    pub saved_albums: Vec<Tile>,
    /// Spotify's personal mixes (Daily Mix, Discover Weekly, ...); empty
    /// without a shared login, which hides the row.
    pub made_for_you: Vec<Tile>,
    /// Shows you follow.
    pub your_shows: Vec<Tile>,
}

/// The chips at the top of Home.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum HomeFilter {
    #[default]
    All,
    Music,
    Podcasts,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    Off,
    Context,
    Track,
}

/// Outcome of `Playback::advance`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advance {
    /// A new current track was selected; load and play it.
    Play,
    /// Wrapped to the first track by a manual skip; load it paused.
    Paused,
    /// End of the context on auto-advance: stop.
    Stop,
    /// Nothing to advance to.
    Nothing,
}

pub struct Playback {
    /// "Next up": tracks added by the user, played before the rest of the context.
    pub user_queue: VecDeque<Track>,
    /// Set while a user-queue track is playing; `pos` keeps pointing at the last
    /// context track so the context resumes right after it.
    pub from_queue: Option<Track>,
    pub queue: Vec<Track>,
    pub order: Vec<usize>,
    pub pos: Option<usize>,
    pub context: Option<(Route, SharedString)>,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub playing: bool,
    position_ms: u64,
    anchor: Option<Instant>,
    pub volume: f32,
    pub muted_from: Option<f32>,
}

impl Playback {
    pub fn new() -> Self {
        Self {
            user_queue: VecDeque::new(),
            from_queue: None,
            queue: Vec::new(),
            order: Vec::new(),
            pos: None,
            context: None,
            shuffle: false,
            repeat: Repeat::Off,
            playing: false,
            position_ms: 0,
            anchor: None,
            volume: 0.7,
            muted_from: None,
        }
    }
    fn context_track(&self) -> Option<&Track> {
        self.pos.and_then(|p| self.order.get(p)).and_then(|&i| self.queue.get(i))
    }
    pub fn current(&self) -> Option<&Track> {
        self.from_queue.as_ref().or_else(|| self.context_track())
    }
    pub fn next_track(&self) -> Option<&Track> {
        if let Some(t) = self.user_queue.front() {
            return Some(t);
        }
        let p = self.pos?;
        let n = if p + 1 < self.order.len() {
            p + 1
        } else if self.repeat == Repeat::Context {
            0
        } else {
            return None;
        };
        self.queue.get(self.order[n])
    }
    /// Move to the next track: the user queue first, then the context.
    pub fn advance(&mut self, auto: bool) -> Advance {
        if let Some(t) = self.user_queue.pop_front() {
            self.from_queue = Some(t);
            return Advance::Play;
        }
        let Some(p) = self.pos else { return Advance::Nothing };
        if p + 1 < self.order.len() {
            self.pos = Some(p + 1);
        } else if self.repeat == Repeat::Context {
            self.pos = Some(0);
        } else if auto {
            return Advance::Stop;
        } else {
            self.pos = Some(0);
            self.from_queue = None;
            return Advance::Paused;
        }
        self.from_queue = None;
        Advance::Play
    }
    /// Step back: from a user-queue track this returns to the context track
    /// before it. Returns false when already at the start.
    pub fn retreat(&mut self) -> bool {
        if self.from_queue.take().is_some() {
            return self.pos.is_some();
        }
        match self.pos {
            Some(p) if p > 0 => {
                self.pos = Some(p - 1);
                true
            }
            _ => false,
        }
    }
    /// Upcoming context tracks in play order, with their `order` index.
    pub fn upcoming(&self, limit: usize) -> Vec<(usize, &Track)> {
        let Some(p) = self.pos else { return Vec::new() };
        (p + 1..self.order.len())
            .take(limit)
            .filter_map(|k| self.queue.get(self.order[k]).map(|t| (k, t)))
            .collect()
    }
    /// Jump to the `i`th user-queue entry, dropping the ones before it.
    pub fn jump_user_queue(&mut self, i: usize) -> bool {
        if i >= self.user_queue.len() {
            return false;
        }
        self.user_queue.drain(..i);
        self.from_queue = self.user_queue.pop_front();
        true
    }
    /// Jump to the context track at play-order index `k`.
    pub fn jump_order(&mut self, k: usize) -> bool {
        if k >= self.order.len() {
            return false;
        }
        self.pos = Some(k);
        self.from_queue = None;
        true
    }
    pub fn position_ms(&self) -> u64 {
        let base = self.position_ms
            + self.anchor.map(|a| a.elapsed().as_millis() as u64).unwrap_or(0);
        let dur = self.current().map(|t| t.duration_ms).unwrap_or(0);
        if dur > 0 { base.min(dur) } else { base }
    }
    fn set_position(&mut self, ms: u64, playing: bool) {
        self.position_ms = ms;
        self.playing = playing;
        self.anchor = playing.then(Instant::now);
    }
    pub fn is_current_context(&self, route: &Route) -> bool {
        self.context.as_ref().is_some_and(|(r, _)| r == route)
    }
}

pub enum EngineState {
    Connecting,
    Ready(Arc<Engine>),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Drag {
    Seek,
    Volume,
}

pub struct Root {
    /// Artist id -> whether the user follows them (None while loading).
    pub following: HashMap<String, Option<bool>>,
    /// Home filter chip: false = All, true = Music.
    pub home_filter: HomeFilter,
    /// Home's podcast rows (heading, shows), fetched the first time the
    /// Podcasts chip is picked.
    pub podcast_rows: Option<Load<Vec<(String, Vec<Tile>)>>>,
    /// Episode pages by id.
    pub episodes: HashMap<String, Load<Track>>,
    /// Browse category pages by `spotify:page:` URI.
    pub browse_pages: HashMap<String, Load<crate::pathfinder::BrowsePage>>,
    /// Episodes in Your Episodes (filled as pages that show them load).
    pub saved_episode_ids: HashSet<String>,
    /// The Lyrics page fills the main panel.
    pub lyrics_view: bool,
    pub lyrics_scroll: gpui::ScrollHandle,
    /// Full screen mode (and whether the window has reached native full screen yet).
    pub fullscreen: bool,
    pub fullscreen_seen: bool,
    /// Miniplayer: the window size to go back to.
    pub mini: Option<gpui::Size<Pixels>>,
    /// Set during a render when something is mid-animation: the frame then
    /// requests the next one.
    pub animating: bool,
    /// Hover fades: element key -> (hovered, value when it changed, when).
    pub hover_anim: HashMap<SharedString, (bool, f32, Instant)>,
    /// Right panel open/close: (target open, eased value when it changed, when).
    pub panel_anim: (bool, f32, Instant),
    /// Main view fade-in: (what is showing, since when).
    pub page_anim: (String, Instant),
    /// This frame's right panel openness (0..1), for layout math.
    pub panel_v: f32,
    /// (authorize URL, which login) while a browser login is pending.
    pub login_prompt: Option<(String, &'static str)>,
    pub api: Api,
    pub engine: EngineState,
    pub images: Entity<Images>,
    liked_play_pending: bool,
    pub history: Vec<Route>,
    pub hist_idx: usize,
    pub me: Option<User>,
    pub web_error: Option<String>,
    pub library: Load<Vec<Tile>>,
    pub lib_filter: Option<TileKind>,
    pub lib: LibraryUi,
    pub search_ui: SearchUi,
    pub liked_ids: HashSet<String>,
    pub home: Load<HomeData>,
    pub collections: HashMap<String, Load<Collection>>,
    pub artists: HashMap<String, Load<ArtistPage>>,
    pub artist_ui: HashMap<String, ArtistUi>,
    /// Estimated main-panel width, refreshed on every render (card rows).
    pub main_w: f32,
    pub search_query: String,
    pub search: Option<Load<SearchResults>>,
    search_seq: u64,
    pub search_focus: FocusHandle,
    pub root_focus: FocusHandle,
    pub playback: Playback,
    pub right_panel: bool,
    /// Right panel shows the Queue instead of Now playing.
    pub queue_view: bool,
    /// Which tab of the queue panel is showing.
    pub queue_tab: crate::ui::queue::QueueTab,
    /// The Web API's recently-played list, newest first.
    pub server_recent: Vec<crate::history::Played>,
    /// When `server_recent` was last fetched, to refresh it on opening the tab.
    pub server_recent_at: Option<Instant>,
    /// Tracks that started playing in Riff (persisted).
    pub play_history: crate::history::History,
    /// Right panel shows Friend activity (wins over `queue_view`).
    pub friends_view: bool,
    pub social: std::sync::Arc<crate::social::Social>,
    pub friends: Option<Load<Vec<crate::social::Friend>>>,
    pub friends_at: Option<Instant>,
    pub friends_loading: bool,
    /// Credits + artist bio per track id; `None` while loading.
    pub np_info: HashMap<String, Option<crate::ui::social::NpInfo>>,
    pub menu: Option<crate::ui::menu::ContextMenu>,
    /// Open popover (devices, page "...", library "+", avatar).
    pub popup: Option<crate::ui::popup::Popup>,
    /// The open menu item whose submenu shows.
    pub popup_sub: Option<usize>,
    /// Your playlists as Spotify lists them (owner, public flag).
    pub my_playlists: Vec<Playlist>,
    /// "Delete from Your Library?" for a playlist: (id, name).
    pub confirm_delete: Option<(String, String)>,
    pub recent_searches: Vec<crate::recent::RecentItem>,
    /// Your Library's folders (and which playlists are on your profile).
    pub rootlist: Option<crate::spot::Rootlist>,
    /// "Exclude from your taste profile" state by uri (`ignoreinrecs`).
    pub excluded: HashMap<String, bool>,
    /// "Don't play this artist" state by artist uri (`artistban`).
    pub banned: HashMap<String, bool>,
    /// Profiles you follow, by user id.
    pub following_users: HashMap<String, bool>,
    /// Private session: Riff keeps no history of what you play.
    pub private_session: bool,
    /// The blue notice at the bottom ("Link copied to clipboard"), and a
    /// counter so an older one's timer doesn't clear a newer one.
    pub toast: Option<(SharedString, u64)>,
    pub dialog: Option<crate::ui::dialogs::Dialog>,
    /// The Jam you're hosting.
    pub jam: Option<crate::spot::Jam>,
    /// The popover an outside click just closed, so the click on its own button doesn't reopen it.
    popup_dismissed: Option<(&'static str, Instant)>,
    pub devices: crate::ui::popup::DevicesUi,
    pub settings: crate::ui::settings::SettingsUi,
    /// The artist whose About dialog is open.
    pub about: Option<String>,
    /// Starts the audio engine and pumps its events; replacing it restarts playback.
    engine_task: Option<Task<()>>,
    pub drag: Option<Drag>,
    pub seek_preview: Option<f32>,
    pub seek_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub volume_bounds: Rc<Cell<Bounds<Pixels>>>,
    media: Option<crate::media::Media>,
    saver: crate::persist::Saver,
    /// librespot session is being re-established; engine calls are skipped.
    pub reconnecting: bool,
    /// Short "Can't play this right now" status after a track failed to load.
    pub play_notice: Option<String>,
    /// Consecutive load failures; auto-skip stops after a few so a dead account doesn't flip through the queue.
    play_failures: u32,
    _tasks: Vec<Task<()>>,
}

impl Root {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let api = Api::new();
        let images = cx.new(|_| Images::new(api.clone()));
        cx.observe(&images, |_, _, cx| cx.notify()).detach();
        let root_focus = cx.focus_handle();
        window.focus(&root_focus);

        let mut this = Self {
            following: HashMap::new(),
            home_filter: HomeFilter::default(),
            podcast_rows: None,
            episodes: HashMap::new(),
            browse_pages: HashMap::new(),
            saved_episode_ids: HashSet::new(),
            lyrics_view: false,
            lyrics_scroll: gpui::ScrollHandle::new(),
            fullscreen: false,
            fullscreen_seen: false,
            mini: None,
            animating: false,
            hover_anim: HashMap::new(),
            panel_anim: (false, 0., Instant::now() - Duration::from_secs(5)),
            page_anim: (String::new(), Instant::now() - Duration::from_secs(5)),
            panel_v: 0.,
            login_prompt: None,
            api,
            engine: EngineState::Connecting,
            images,
            liked_play_pending: false,
            history: vec![Route::Home],
            hist_idx: 0,
            me: None,
            web_error: None,
            library: Load::Loading,
            lib_filter: None,
            lib: LibraryUi::new(cx),
            search_ui: SearchUi::new(cx),
            liked_ids: HashSet::new(),
            home: Load::Loading,
            collections: HashMap::new(),
            artists: HashMap::new(),
            artist_ui: HashMap::new(),
            main_w: 900.,
            search_query: String::new(),
            search: None,
            search_seq: 0,
            search_focus: cx.focus_handle(),
            root_focus,
            playback: Playback::new(),
            queue_view: false,
            menu: None,
            popup: None,
            popup_dismissed: None,
            popup_sub: None,
            my_playlists: Vec::new(),
            confirm_delete: None,
            recent_searches: crate::recent::load(),
            rootlist: None,
            excluded: HashMap::new(),
            banned: HashMap::new(),
            following_users: HashMap::new(),
            private_session: false,
            toast: None,
            dialog: None,
            jam: None,
            devices: crate::ui::popup::DevicesUi::new(),
            settings: crate::ui::settings::SettingsUi::new(cx),
            about: None,
            engine_task: None,
            right_panel: true,
            queue_tab: Default::default(),
            server_recent: Vec::new(),
            server_recent_at: None,
            play_history: crate::history::History::load(),
            friends_view: false,
            social: std::sync::Arc::new(crate::social::Social::new(crate::social::http_client())),
            friends: None,
            friends_at: None,
            friends_loading: false,
            np_info: HashMap::new(),
            drag: None,
            seek_preview: None,
            seek_bounds: Rc::new(Cell::new(Bounds::default())),
            volume_bounds: Rc::new(Cell::new(Bounds::default())),
            media: None,
            saver: crate::persist::Saver::new(),
            reconnecting: false,
            play_notice: None,
            play_failures: 0,
            _tasks: Vec::new(),
        };
        this.wire_search(window, cx);
        this.wire_library(window, cx);
        this.wire_settings(window, cx);
        this.init_glue(cx);
        this.start(cx);
        this.start_device_poll(cx);
        this.maybe_open_settings_on_launch(window, cx);
        if let Some(shot) = crate::shot::config() {
            this.run_shot(shot, window, cx);
        }
        this
    }

    /// Serve the local control socket (see control.rs).
    fn start_control(&mut self, cx: &mut Context<Self>) {
        if std::env::var_os("RIFF_SHOT").is_some() {
            return; // headless test runs must not take over the real socket
        }
        let mut rx = crate::control::listen();
        let task = cx.spawn(async move |this, cx| {
            while let Some(req) = rx.recv().await {
                let reply = this
                    .update(cx, |this, cx| this.handle_control(&req.line, cx))
                    .unwrap_or_else(|_| "{\"error\":\"app gone\"}".into());
                let _ = req.reply.send(reply);
            }
        });
        self._tasks.push(task);
    }

    fn handle_control(&mut self, line: &str, cx: &mut Context<Self>) -> String {
        let (cmd, arg) = line.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((line, ""));
        let err = |m: String| serde_json::json!({ "error": m }).to_string();
        match cmd {
            "state" => {}
            "play" => {
                let route = match arg.split_once(':') {
                    None if arg == "liked" => Some(Route::Liked),
                    Some(("playlist", id)) => Some(Route::Playlist(id.into())),
                    Some(("album", id)) => Some(Route::Album(id.into())),
                    Some(("artist", id)) => Some(Route::Artist(id.into())),
                    Some(("lib", n)) => match &self.library {
                        Load::Ready(tiles) => n.parse::<usize>().ok().and_then(|n| tiles.get(n)).map(|t| t.route.clone()),
                        _ => return err("library not loaded yet".into()),
                    },
                    _ => None,
                };
                let Some(route) = route else { return err(format!("bad route {arg:?}")) };
                // A fresh start of that list, even if it is the current context.
                self.playback.context = None;
                self.play_route(&route, cx);
            }
            "pause" => {
                if self.playback.playing {
                    self.toggle_play(cx)
                }
            }
            "resume" => {
                if !self.playback.playing {
                    self.toggle_play(cx)
                }
            }
            "toggle" => self.toggle_play(cx),
            "next" => self.next(false, cx),
            "prev" => self.previous(cx),
            "seek" => match arg.parse::<u64>() {
                Ok(ms) => self.seek_ms(ms, cx),
                Err(_) => return err("seek needs ms".into()),
            },
            "volume" => match arg.parse::<f32>() {
                Ok(v) => self.set_volume(v, cx),
                Err(_) => return err("volume needs 0.0-1.0".into()),
            },
            _ => return err(format!("unknown command {cmd:?}")),
        }
        let t = self.playback.current();
        serde_json::json!({
            "engine": match &self.engine {
                EngineState::Ready(e) => e.backend_name().to_string(),
                EngineState::Connecting => "connecting".into(),
                EngineState::Failed(e) => format!("failed: {e}"),
            },
            "track": t.map(|t| t.name.clone()),
            "artist": t.map(|t| t.artist_names()),
            "uri": t.map(|t| t.uri.clone()),
            "playing": self.playback.playing,
            "position_ms": self.playback.position_ms(),
            "duration_ms": t.map(|t| t.duration_ms),
            "volume": self.playback.volume,
            "context": self.playback.context.as_ref().map(|(_, n)| n.to_string()),
            "notice": self.play_notice.as_ref().map(|n| n.to_string()),
        })
        .to_string()
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.start_control(cx);
        // Progress ticker: repaint while playing.
        let ticker = cx.spawn(async move |this, cx| {
            // Redraw only when the shown second changes: the progress bar moves
            // ~3px a second, and every redraw rebuilds the whole window.
            let mut shown_sec = u64::MAX;
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let alive = this
                    .update(cx, |this, cx| {
                        let login = crate::auth::pending_login().map(|p| (p.url, p.step));
                        let sec = if this.playback.playing { this.playback.position_ms() / 1000 } else { u64::MAX };
                        if sec != shown_sec || login != this.login_prompt {
                            shown_sec = sec;
                            this.login_prompt = login;
                            cx.notify();
                        }
                        this.glue_tick(cx);
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        });
        self._tasks.push(ticker);

        // Web API login first (it may open the browser), then the audio
        // engine, so the two OAuth callbacks never race for the port.
        let api = self.api.clone();
        let boot = cx.spawn(async move |this, cx| {
            let login = rt::run({
                let api = api.clone();
                async move { api.ensure_login().await }
            })
            .await;
            if let Err(err) = login {
                this.update(cx, |this, cx| {
                    this.web_error = Some(format!("{err:#}"));
                    this.library = Load::Failed(format!("{err:#}"));
                    this.home = Load::Failed(format!("{err:#}"));
                    cx.notify();
                })
                .ok();
            } else {
                crate::mark("login ok");
                this.update(cx, |this, cx| this.load_initial(cx)).ok();
            }

            this.update(cx, |this, cx| this.start_engine(cx)).ok();
        });
        self._tasks.push(boot);
    }

    /// Start the audio engine (Soloist when it is set up, else librespot) and
    /// pump its events. Calling it again restarts playback, e.g. after
    /// Settings installed Soloist: the current track is reloaded on the new engine.
    pub(crate) fn start_engine(&mut self, cx: &mut Context<Self>) {
        if let EngineState::Ready(old) = &self.engine {
            old.shutdown();
        }
        self.engine = EngineState::Connecting;
        let http = self.api.http().clone();
        // Replacing the task drops the old event pump.
        self.engine_task = Some(cx.spawn(async move |this, cx| {
            let started = rt::run(async move { Engine::start(http).await }).await;
            match started {
                Ok((engine, mut events)) => {
                    this.update(cx, |this, cx| {
                        engine.set_volume(this.playback.volume);
                        engine.set_shuffle(this.playback.shuffle);
                        let r = this.playback.repeat;
                        engine.set_repeat(r == Repeat::Context, r == Repeat::Track);
                        this.engine = EngineState::Ready(engine);
                        crate::mark("engine ready");
                        this.on_engine_ready();
                        cx.notify();
                    })
                    .ok();
                    while let Some(ev) = events.recv().await {
                        if this.update(cx, |this, cx| this.on_player_event(ev, cx)).is_err() {
                            break;
                        }
                    }
                }
                Err(err) => {
                    log::error!("engine: {err:#}");
                    this.update(cx, |this, cx| {
                        this.engine = EngineState::Failed(format!("{err:#}"));
                        cx.notify();
                    })
                    .ok();
                }
            }
        }));
        cx.notify();
    }

    fn load_initial(&mut self, cx: &mut Context<Self>) {
        // Reserve the Liked slot so opening Liked Songs while the startup fetch
        // is running waits for it instead of starting a second full fetch.
        self.collections.entry("liked".into()).or_insert(Load::Loading);

        // 1. Instant: last session's library/home from disk (refreshed below).
        if std::env::var_os("RIFF_NO_SNAPSHOT").is_some() {
            log::info!("RIFF_NO_SNAPSHOT: ignoring snapshot.json for this run");
        } else if let Some(snap) = Snapshot::load() {
            crate::mark("snapshot loaded");
            self.apply_snapshot(&snap);
            cx.notify();
        }

        // 1b. Liked Songs straight from the disk cache (validated in step 3).
        cx.spawn(async move |this, cx| {
            let cached = rt::run(async { Ok(Api::liked_tracks_cached().await) }).await.ok().flatten();
            let Some(tracks) = cached else { return };
            this.update(cx, |this, cx| {
                if matches!(this.collections.get("liked"), Some(Load::Loading)) {
                    crate::mark("liked shown from disk cache");
                    this.liked_ids = tracks.iter().filter_map(|t| t.id.clone()).collect();
                    let c = this.make_collection(
                        Route::Liked, "Playlist", "Liked Songs".into(), None, this.me_name(), None, tracks, true,
                    );
                    this.collections.insert("liked".into(), Load::Ready(c));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();

        // 2. Everything needed for the first screen, fetched concurrently.
        let api = self.api.clone();
        cx.spawn(async move |this, cx| {
            let fetched = rt::run({
                let api = api.clone();
                async move {
                    let t0 = Instant::now();
                    let t = |name: &'static str| move || log::info!("timing: refresh {name} +{} ms", t0.elapsed().as_millis());
                    let (me, pl, al, ar, recent, top_artists, top_tracks, liked_count, made, shows, ep_count) = tokio::join!(
                        async { let r = api.me().await; t("me")(); r },
                        async { let r = api.my_playlists().await; t("playlists")(); r },
                        async { let r = api.saved_albums().await; t("albums")(); r },
                        async { let r = api.followed_artists().await; t("artists")(); r },
                        async { let r = api.recently_played().await; t("recent")(); r },
                        async { let r = api.top_artists().await; t("top_artists")(); r },
                        async { let r = api.top_tracks().await; t("top_tracks")(); r },
                        async { let r = api.liked_count().await; t("liked_count")(); r },
                        async { let r = api.made_for_you().await; t("made_for_you")(); r },
                        async { let r = api.saved_shows().await; t("shows")(); r },
                        async { let r = api.saved_episode_count().await; t("episode_count")(); r },
                    );
                    anyhow::Ok(Snapshot {
                        me: me.ok(),
                        playlists: pl?,
                        albums: al.unwrap_or_else(|e| { log::warn!("saved albums: {e:#}"); Vec::new() }),
                        artists: ar.unwrap_or_else(|e| { log::warn!("followed artists: {e:#}"); Vec::new() }),
                        recent_plays: recent.unwrap_or_else(|e| { log::warn!("recently played: {e:#}"); Vec::new() }),
                        recent: Vec::new(),
                        top_artists: top_artists.unwrap_or_else(|e| { log::warn!("top artists: {e:#}"); Vec::new() }),
                        top_tracks: top_tracks.unwrap_or_else(|e| { log::warn!("top tracks: {e:#}"); Vec::new() }),
                        liked_count: liked_count.ok(),
                        // A failed refresh keeps the last list instead of blanking the row.
                        made_for_you: made.unwrap_or_else(|e| {
                            log::warn!("made for you: {e:#}");
                            if std::env::var_os("RIFF_NO_SNAPSHOT").is_some() {
                                return Vec::new();
                            }
                            Snapshot::load().map(|s| s.made_for_you).unwrap_or_default()
                        }),
                        shows: shows.unwrap_or_else(|e| { log::warn!("saved shows: {e:#}"); Vec::new() }),
                        episode_count: ep_count.ok(),
                    })
                }
            })
            .await;
            this.update(cx, |this, cx| {
                match fetched {
                    Ok(snap) => {
                        crate::mark("network refresh done");
                        this.apply_snapshot(&snap);
                        // Folders come from Spotify's own rootlist, after the library.
                        this.load_rootlist(cx);
                        if std::env::var_os("RIFF_SHOT").is_none() {
                            std::thread::spawn(move || snap.save());
                        }
                    }
                    Err(err) if matches!(this.library, Load::Loading) => {
                        this.library = Load::Failed(format!("{err:#}"));
                        this.home = Load::Failed(format!("{err:#}"));
                    }
                    Err(err) => log::warn!("library refresh failed, showing cached: {err:#}"),
                }
                cx.notify();
            })
            .ok();

            // 3. Background: every liked track id, for the hearts on track rows.
            let liked = rt::run({
                let api = api.clone();
                async move { api.liked_tracks().await }
            })
            .await;
            if let Ok(liked) = liked {
                crate::mark("liked tracks fetched");
                this.update(cx, |this, cx| {
                    this.liked_ids = liked.iter().filter_map(|t| t.id.clone()).collect();
                    // Replace the cached copy only if it actually changed.
                    let unchanged = matches!(this.collections.get("liked"), Some(Load::Ready(c))
                        if c.tracks.len() == liked.len()
                            && c.tracks.iter().zip(&liked).all(|(a, b)| a.id == b.id));
                    if !unchanged {
                        let c = this.make_collection(
                            Route::Liked,
                            "Playlist",
                            "Liked Songs".into(),
                            None,
                            this.me_name(),
                            None,
                            liked,
                            true,
                        );
                        this.collections.insert("liked".into(), Load::Ready(c));
                    }
                    if this.liked_play_pending {
                        this.liked_play_pending = false;
                        this.play_route(&Route::Liked, cx);
                    }
                    cx.notify();
                })
                .ok();
            } else {
                this.update(cx, |this, cx| {
                    if matches!(this.collections.get("liked"), Some(Load::Loading)) {
                        this.collections.remove("liked");
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn run_shot(&mut self, shot: crate::shot::ShotConfig, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(script_file) = script::script_path() {
            let out_dir = shot.path.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| ".".into());
            let task = cx.spawn_in(window, async move |this, cx| {
                // Wait for the library and the engine so the script sees a ready app.
                for _ in 0..300 {
                    let ready = this
                        .update(cx, |this, _| {
                            matches!(this.library, Load::Ready(_) | Load::Failed(_))
                                && !matches!(this.engine, EngineState::Connecting)
                        })
                        .unwrap_or(true);
                    if ready {
                        break;
                    }
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                }
                cx.background_executor().timer(Duration::from_millis(800)).await;
                script::run(this.clone(), cx, script_file, out_dir).await;
                let _ = this.update(cx, |_, cx| cx.quit());
            });
            self._tasks.push(task);
            return;
        }
        let task = cx.spawn_in(window, async move |this, cx| {
            // Wait (up to 30 s) for the library so routes like lib:3 resolve.
            for _ in 0..300 {
                let ready = this.update(cx, |this, _| matches!(this.library, Load::Ready(_) | Load::Failed(_))).unwrap_or(true);
                if ready {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
            if let Some(route) = shot.route.clone() {
                this.update_in(cx, |this, window, cx| {
                    let target = match route.split_once(':') {
                        None if route == "liked" => Some(Route::Liked),
                        None if route == "search" => Some(Route::Search(String::new())),
                        None => Some(Route::Home),
                        Some(("search", q)) => Some(Route::Search(q.to_string())),
                        Some(("playlist", id)) => Some(Route::Playlist(id.into())),
                        Some(("album", id)) => Some(Route::Album(id.into())),
                        Some(("artist", id)) => Some(Route::Artist(id.into())),
                        Some(("lib", n)) => match &this.library {
                            Load::Ready(tiles) => n.parse::<usize>().ok().and_then(|n| tiles.get(n)).map(|t| t.route.clone()),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(r) = target {
                        this.navigate(r, window, cx);
                    }
                })
                .ok();
            }
            // RIFF_PLAY=route: once the engine is up, press play on the page we
            // navigated to, exactly like a user would (UI + queue + engine).
            if crate::shot_play_uri().as_deref() == Some("route") {
                for _ in 0..300 {
                    let ready = this.update(cx, |this, _| matches!(this.engine, EngineState::Ready(_))).unwrap_or(true);
                    if ready {
                        break;
                    }
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                }
                // Collections load async; retry until the queue actually has tracks.
                for _ in 0..100 {
                    let started = this
                        .update(cx, |this, cx| {
                            let route = this.route().clone();
                            this.play_route(&route, cx);
                            this.playback.is_current_context(&route)
                        })
                        .unwrap_or(true);
                    if started {
                        break;
                    }
                    cx.background_executor().timer(Duration::from_millis(200)).await;
                }
                // RIFF_TEST_END=1: jump to 5 s before the end to check auto-advance.
                if std::env::var_os("RIFF_TEST_END").is_some() {
                    cx.background_executor().timer(Duration::from_millis(2500)).await;
                    this.update(cx, |this, cx| {
                        if let Some(d) = this.playback.current().map(|t| t.duration_ms) {
                            this.seek_ms(d.saturating_sub(5000), cx);
                        }
                    })
                    .ok();
                }
            }
            // Idle probe: renders during the quiet second half of the wait.
            let half = Duration::from_millis(shot.delay_ms / 2);
            cx.background_executor().timer(half).await;
            let r0 = crate::RENDERS.load(std::sync::atomic::Ordering::Relaxed);
            cx.background_executor().timer(half).await;
            let r1 = crate::RENDERS.load(std::sync::atomic::Ordering::Relaxed);
            let ns = crate::RENDER_NS.load(std::sync::atomic::Ordering::Relaxed);
            log::info!(
                "timing: renders total {r1} (avg {:.2} ms in render()), in last {} ms: {}",
                ns as f64 / 1e6 / r1.max(1) as f64,
                half.as_millis(),
                r1 - r0
            );
            this.update_in(cx, |_, window, cx| {
                match crate::shot::capture(window, &shot.path) {
                    Ok(()) => log::info!("shot: wrote {}", shot.path.display()),
                    Err(e) => log::error!("shot: capture failed: {e:#}"),
                }
                cx.quit();
            })
            .ok();
        });
        self._tasks.push(task);
    }

    fn apply_snapshot(&mut self, snap: &Snapshot) {
        crate::mark("library ready");
        if snap.me.is_some() {
            self.me = snap.me.clone();
        }
        self.my_playlists = snap.playlists.clone();
        let mut tiles = vec![Tile::liked(snap.liked_count.map(|n| n as usize))];
        tiles.extend(snap.playlists.iter().map(Tile::playlist));
        tiles.extend(snap.albums.iter().map(Tile::album));
        tiles.extend(snap.artists.iter().map(Tile::artist));
        if snap.episode_count.is_some_and(|n| n > 0) {
            tiles.insert(1, Tile::your_episodes(snap.episode_count.map(|n| n as usize)));
        }
        tiles.extend(snap.shows.iter().map(Tile::show));
        self.server_recent = if snap.recent_plays.is_empty() {
            // An older snapshot has no play times: they sort after local plays.
            snap.recent.iter().map(|t| crate::history::Played { at_ms: 0, track: t.clone() }).collect()
        } else {
            snap.recent_plays.clone()
        };
        self.home = Load::Ready(build_home(
            &tiles,
            &snap.albums,
            self.server_recent.iter().map(|p| p.track.clone()).collect(),
            snap.top_artists.clone(),
            snap.top_tracks.clone(),
            &snap.made_for_you,
            &snap.shows,
        ));
        // Spotify's mixes also sit in Your Library (after your own
        // playlists), as in Spotify's app; Home keeps them in their own row.
        let mut tiles = tiles;
        let at = 1 + snap.playlists.len();
        let mixes: Vec<Tile> = snap
            .made_for_you
            .iter()
            .map(Tile::playlist)
            .filter(|m| !tiles.iter().any(|t| t.route == m.route))
            .collect();
        tiles.splice(at..at, mixes);
        self.library = Load::Ready(tiles);
    }

    pub fn me_name(&self) -> SharedString {
        self.me
            .as_ref()
            .and_then(|m| m.display_name.clone())
            .unwrap_or_else(|| "You".into())
            .into()
    }

    #[allow(clippy::too_many_arguments)]
    fn make_collection(
        &self,
        route: Route,
        kind_label: &str,
        title: SharedString,
        description: Option<SharedString>,
        owner_line: SharedString,
        image: Option<String>,
        tracks: Vec<Track>,
        show_album_column: bool,
    ) -> Collection {
        // header + rows + footer
        let list = ListState::new(tracks.len() + 2, ListAlignment::Top, px(800.));
        Collection {
            route,
            kind_label: kind_label.to_string().into(),
            title,
            description,
            owner_line,
            image,
            tracks,
            show_album_column,
            list,
            album_artist: None,
            avatar: None,
            footer: Vec::new(),
            more_by: Vec::new(),
            year: None,
            show: None,
        }
    }

    // ---------------------------------------------------------------- nav

    pub fn route(&self) -> &Route {
        &self.history[self.hist_idx]
    }

    pub fn navigate(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        self.lyrics_view = false;
        self.hover_anim.clear();
        crate::mark(&format!("navigate {route:?}"));
        if *self.route() != route {
            self.history.truncate(self.hist_idx + 1);
            self.history.push(route.clone());
            self.hist_idx = self.history.len() - 1;
        }
        self.lib.touch(&route);
        // A folder opens in Your Library too.
        if let Route::Folder(hash) = &route {
            self.lib.folder = Some(hash.clone());
        }
        if matches!(route, Route::Search(_)) {
            window.focus(&self.search_focus);
        } else if self.search_focus.is_focused(window) {
            window.focus(&self.root_focus);
        }
        self.sync_search(cx);
        self.ensure_loaded(&route, false, cx);
        cx.notify();
    }

    /// Typing in the search field: update the current search entry in place
    /// (Spotify replaces its /search/<query> URL), or open a new one when the
    /// current page isn't a search with a query.
    pub fn search_typed(&mut self, q: String, window: &mut Window, cx: &mut Context<Self>) {
        match self.route() {
            Route::Search(cur) if !cur.trim().is_empty() || q.trim().is_empty() => {
                self.history[self.hist_idx] = Route::Search(q.clone());
            }
            _ => {
                self.navigate(Route::Search(q.clone()), window, cx);
            }
        }
        self.set_search_query(q, cx);
    }

    /// After a route change: the search field shows the query of the search
    /// page being shown and is empty everywhere else, as on Spotify; the
    /// results follow the page's query.
    fn sync_search(&mut self, cx: &mut Context<Self>) {
        let q = match self.route() {
            Route::Search(q) => q.clone(),
            _ => String::new(),
        };
        self.search_ui.input.update(cx, |i, cx| {
            if i.text() != q {
                i.set_text(&q, cx);
            }
        });
        if matches!(self.route(), Route::Search(_)) && self.search_query != q {
            self.set_search_query(q, cx);
        }
    }

    pub fn can_back(&self) -> bool {
        self.hist_idx > 0
    }
    pub fn can_forward(&self) -> bool {
        self.hist_idx + 1 < self.history.len()
    }
    pub fn back(&mut self, cx: &mut Context<Self>) {
        if self.can_back() {
            self.hist_idx -= 1;
            self.hover_anim.clear();
            self.sync_search(cx);
            cx.notify();
        }
    }
    pub fn forward(&mut self, cx: &mut Context<Self>) {
        if self.can_forward() {
            self.hist_idx += 1;
            self.hover_anim.clear();
            self.sync_search(cx);
            cx.notify();
        }
    }

    /// Fetch a collection/artist page if it isn't loaded. With `play`, start
    /// playing it once ready.
    pub fn ensure_loaded(&mut self, route: &Route, play: bool, cx: &mut Context<Self>) {
        if let Route::Artist(id) = route {
            if !self.artists.contains_key(id) {
                self.artists.insert(id.clone(), Load::Loading);
                let api = self.api.clone();
                let social = self.social.clone();
                let id = id.clone();
                cx.spawn(async move |this, cx| {
                    // Spotify's own API first: one request, and the Web API no
                    // longer gives this app followers or top tracks.
                    let res = rt::run({
                        let id = id.clone();
                        async move {
                            match crate::pathfinder::artist_overview(&social, &id).await {
                                Ok(o) => Ok(ArtistPage::from_overview(o)),
                                Err(e) => {
                                    log::warn!("artist {id} via pathfinder: {e:#}; using the Web API");
                                    let (artist, top, albums, related) = api.artist(&id).await?;
                                    Ok(ArtistPage { artist, top, albums: dedupe_albums(albums), related, info: None })
                                }
                            }
                        }
                    })
                    .await;
                    this.update(cx, |this, cx| {
                        let page = match res {
                            Ok(p) => Load::Ready(p),
                            Err(e) => Load::Failed(format!("{e:#}")),
                        };
                        this.artists.insert(id.clone(), page);
                        if play {
                            this.play_route(&Route::Artist(id), cx);
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            } else if play {
                self.play_route(route, cx);
            }
            return;
        }

        if let Route::Episode(id) = route {
            if !self.episodes.contains_key(id) {
                self.episodes.insert(id.clone(), Load::Loading);
                let api = self.api.clone();
                let id = id.clone();
                cx.spawn(async move |this, cx| {
                    let res = rt::run({
                        let id = id.clone();
                        async move { api.episode(&id).await }
                    })
                    .await;
                    this.update(cx, |this, cx| {
                        let ok = res.is_ok();
                        this.episodes.insert(id.clone(), res.map_or_else(|e| Load::Failed(format!("{e:#}")), Load::Ready));
                        if play && ok {
                            this.play_route(&Route::Episode(id), cx);
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            } else if play {
                self.play_route(route, cx);
            }
            return;
        }

        let Some(key) = route.collection_key() else { return };
        match self.collections.get(&key) {
            Some(Load::Ready(_)) => {
                if play {
                    self.play_route(route, cx);
                }
                return;
            }
            Some(Load::Loading) => {
                if play && key == "liked" {
                    self.liked_play_pending = true;
                }
                return;
            }
            _ => {}
        }
        self.collections.insert(key.clone(), Load::Loading);
        let nav_start = Instant::now();
        if matches!(route, Route::Show(_) | Route::Episodes) {
            self.load_podcast_collection(route.clone(), key, play, cx);
            return;
        }
        if let Route::Playlist(id) = route {
            // Show the last-seen copy straight from disk while the network
            // fetch (below) checks whether it is still current.
            let id = id.clone();
            let (route, key) = (route.clone(), key.clone());
            cx.spawn(async move |this, cx| {
                let cached = rt::run(async move { Ok(Api::playlist_cached(&id).await) }).await.ok().flatten();
                let Some((p, tracks)) = cached else { return };
                this.update(cx, |this, cx| {
                    if matches!(this.collections.get(&key), Some(Load::Loading)) {
                        let loaded = this.build_collection(&route, &key, Ok((Some(p), None, tracks)), cx);
                        crate::mark(&format!("collection {key} shown from disk (+{} ms after request)", nav_start.elapsed().as_millis()));
                        this.collections.insert(key, loaded);
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        let api = self.api.clone();
        let social = self.social.clone();
        let route = route.clone();
        cx.spawn(async move |this, cx| {
            let r2 = route.clone();
            let fetched = rt::run(async move {
                match r2 {
                    Route::Playlist(id) => playlist_with_tracks(&api, &social, &id).await.map(|(p, t)| (Some(p), None, t)),
                    Route::Album(id) => api.album(&id).await.map(|(a, t)| (None, Some(a), t)),
                    Route::Liked => api.liked_tracks().await.map(|t| (None, None, t)),
                    _ => unreachable!(),
                }
            })
            .await;
            this.update(cx, |this, cx| {
                let loaded = this.build_collection(&route, &key, fetched, cx);
                crate::mark(&format!("collection {key} ready (+{} ms after request)", nav_start.elapsed().as_millis()));
                // Keep the disk-cache copy (and its scroll position) if the
                // network says nothing changed.
                let unchanged = match (this.collections.get(&key), &loaded) {
                    (Some(Load::Ready(old)), Load::Ready(new)) => {
                        old.title == new.title
                            && old.tracks.len() == new.tracks.len()
                            && old.tracks.iter().zip(&new.tracks).all(|(a, b)| a.id == b.id)
                    }
                    _ => false,
                };
                if !unchanged {
                    this.collections.insert(key, loaded);
                }
                if play {
                    this.play_route(&route, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A show page or Your Episodes: episodes in a collection, so playback,
    /// the queue and the sticky header work as on any list.
    fn load_podcast_collection(&mut self, route: Route, key: String, play: bool, cx: &mut Context<Self>) {
        let api = self.api.clone();
        cx.spawn(async move |this, cx| {
            let r2 = route.clone();
            let fetched = rt::run(async move {
                match r2 {
                    Route::Show(id) => api.show(&id).await.map(|(s, eps)| (Some(s), eps)),
                    _ => api.saved_episodes().await.map(|eps| (None, eps)),
                }
            })
            .await;
            this.update(cx, |this, cx| {
                let loaded = match fetched {
                    Ok((Some(show), eps)) => {
                        let desc = Some(strip_html(&show.description)).filter(|d| !d.is_empty()).map(Into::into);
                        let mut c = this.make_collection(
                            route.clone(),
                            "Podcast",
                            show.name.clone().into(),
                            desc,
                            show.publisher.clone().into(),
                            show.image(640),
                            eps,
                            false,
                        );
                        c.show = Some(show);
                        Load::Ready(c)
                    }
                    Ok((None, eps)) => {
                        this.saved_episode_ids = eps.iter().filter_map(|t| t.id.clone()).collect();
                        Load::Ready(this.make_collection(
                        route.clone(),
                        "Playlist",
                        "Your Episodes".into(),
                        None,
                        this.me_name(),
                        None,
                        eps,
                        false,
                    ))
                    }
                    Err(e) => Load::Failed(format!("{e:#}")),
                };
                this.collections.insert(key, loaded);
                if play {
                    this.play_route(&route, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Whether you follow a show (it is in Your Library).
    pub fn follows_show(&self, id: &str) -> bool {
        matches!(&self.library, Load::Ready(tiles) if tiles.iter().any(|t| t.route == Route::Show(id.to_string())))
    }

    /// Whether an album or playlist is in Your Library.
    pub fn in_library(&self, route: &Route) -> bool {
        matches!(&self.library, Load::Ready(tiles) if tiles.iter().any(|t| &t.route == route))
    }

    /// Save / remove an album or playlist: updates Your Library at once, then Spotify.
    pub fn toggle_in_library(&mut self, tile: Tile, cx: &mut Context<Self>) {
        let save = !self.in_library(&tile.route);
        if let Load::Ready(tiles) = &mut self.library {
            if save {
                tiles.insert(tiles.len().min(1), tile.clone());
            } else {
                tiles.retain(|t| t.route != tile.route);
            }
        }
        let api = self.api.clone();
        let route = tile.route.clone();
        cx.spawn(async move |_, _| {
            let res = rt::run(async move {
                match route {
                    Route::Album(id) => api.set_saved_album(&id, save).await,
                    Route::Playlist(id) => api.set_followed_playlist(&id, save).await,
                    _ => Ok(()),
                }
            })
            .await;
            if let Err(e) = res {
                log::warn!("save to library: {e:#}");
            }
        })
        .detach();
        cx.notify();
    }

    /// Follow / unfollow a show: updates Your Library at once, then Spotify.
    pub fn toggle_follow_show(&mut self, show: Show, cx: &mut Context<Self>) {
        let follow = !self.follows_show(&show.id);
        if let Load::Ready(tiles) = &mut self.library {
            if follow {
                let at = tiles.iter().position(|t| t.kind == TileKind::Show).unwrap_or(tiles.len().min(1));
                tiles.insert(at, Tile::show(&show));
            } else {
                tiles.retain(|t| t.route != Route::Show(show.id.clone()));
            }
        }
        if let Load::Ready(h) = &mut self.home {
            h.your_shows.retain(|t| t.route != Route::Show(show.id.clone()));
            if follow {
                h.your_shows.insert(0, Tile::show(&show));
            }
        }
        let api = self.api.clone();
        let id = show.id.clone();
        cx.spawn(async move |_, _| {
            if let Err(e) = rt::run(async move { api.set_saved_show(&id, follow).await }).await {
                log::warn!("follow show: {e:#}");
            }
        })
        .detach();
        cx.notify();
    }

    /// Home's podcast rows: a few topics, fetched once when first needed.
    pub fn ensure_podcast_rows(&mut self, cx: &mut Context<Self>) {
        if self.podcast_rows.is_some() {
            return;
        }
        self.podcast_rows = Some(Load::Loading);
        let api = self.api.clone();
        cx.spawn(async move |this, cx| {
            let rows = rt::run(async move {
                let hits = futures::future::join_all(
                    PODCAST_TOPICS.iter().map(|(_, q)| api.search_shows(q, 10)),
                )
                .await;
                let mut rows = Vec::new();
                let mut err = None;
                for ((title, _), r) in PODCAST_TOPICS.iter().zip(hits) {
                    match r {
                        Ok(shows) if !shows.is_empty() => {
                            rows.push((title.to_string(), shows.iter().map(Tile::show).collect::<Vec<_>>()))
                        }
                        Ok(_) => {}
                        Err(e) => err = Some(e),
                    }
                }
                match (rows.is_empty(), err) {
                    (true, Some(e)) => Err(e),
                    _ => Ok(rows),
                }
            })
            .await;
            this.update(cx, |this, cx| {
                this.podcast_rows = Some(rows.map_or_else(|e| Load::Failed(format!("{e:#}")), Load::Ready));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Turn a fetch result (or a disk-cache hit) into the page model.
    fn build_collection(
        &mut self,
        route: &Route,
        key: &str,
        fetched: anyhow::Result<(Option<Playlist>, Option<Album>, Vec<Track>)>,
        cx: &mut Context<Self>,
    ) -> Load<Collection> {
        match fetched {
            Ok((Some(p), _, tracks)) => {
                let owner = p.owner.display_name.clone().unwrap_or(p.owner.id.clone());
                let mut owner_line = owner;
                if let Some(f) = p.followers.as_ref().and_then(|f| f.total).filter(|f| *f > 0) {
                    owner_line.push_str(&format!(" • {} {}", fmt_count(f as u64), if f == 1 { "save" } else { "saves" }));
                }
                let desc = p
                    .description
                    .clone()
                    .filter(|d| !d.is_empty())
                    .map(|d| strip_html(&d).into());
                let c = self.make_collection(
                    route.clone(),
                    "Playlist",
                    p.name.clone().into(),
                    desc,
                    owner_line.into(),
                    p.image(640),
                    tracks,
                    true,
                );
                self.load_owner_avatar(key.to_string(), p.id.clone(), p.owner.id.clone(), cx);
                Load::Ready(c)
            }
            Ok((_, Some(a), tracks)) => {
                let artist = a.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
                let year = a.release_date.as_deref().and_then(|d| d.get(..4)).unwrap_or("");
                let kind = match a.album_type.as_deref() {
                    Some("single") => "Single",
                    Some("compilation") => "Compilation",
                    _ => "Album",
                };
                let mut c = self.make_collection(
                    route.clone(),
                    kind,
                    a.name.clone().into(),
                    None,
                    format!("{artist} • {year}").into(),
                    pick_image(&a.images, 640),
                    tracks,
                    false,
                );
                c.album_artist = a.artists.first().and_then(|r| Some((r.id.clone()?, r.name.clone())));
                c.year = a.release_date.as_deref().and_then(|d| d.get(..4)).map(str::to_string);
                if let Some(d) = a.release_date.as_deref() {
                    c.footer.push(fmt_date_long(d));
                }
                for cr in &a.copyrights {
                    c.footer.push(fmt_copyright(&cr.kind, &cr.text));
                }
                if c.footer.len() == 1 {
                    if let Some(l) = a.label.as_deref().filter(|l| !l.is_empty()) {
                        c.footer.push(l.to_string());
                    }
                }
                if let Some((artist_id, _)) = c.album_artist.clone() {
                    self.load_album_extras(key.to_string(), a.id.clone(), artist_id, cx);
                }
                Load::Ready(c)
            }
            Ok((None, None, tracks)) => {
                self.liked_ids = tracks.iter().filter_map(|t| t.id.clone()).collect();
                Load::Ready(self.make_collection(
                    Route::Liked,
                    "Playlist",
                    "Liked Songs".into(),
                    None,
                    self.me_name(),
                    None,
                    tracks,
                    true,
                ))
            }
            Err(e) => Load::Failed(format!("{e:#}")),
        }
    }

    /// The playlist owner's avatar for the header: Spotify's own API first
    /// (it has it inline with the playlist), the Web API's user profile if
    /// that fails. No avatar is fine: the header just shows the name.
    fn load_owner_avatar(&mut self, key: String, playlist_id: String, owner_id: String, cx: &mut Context<Self>) {
        let api = self.api.clone();
        let social = self.social.clone();
        cx.spawn(async move |this, cx| {
            let res = rt::run(async move {
                match crate::pathfinder::playlist_owner_avatar(&social, &playlist_id).await {
                    Ok(url) => anyhow::Ok(url),
                    Err(e) => {
                        log::warn!("owner avatar via pathfinder: {e:#}; using the Web API");
                        api.user_avatar(&owner_id).await
                    }
                }
            })
            .await;
            let url = match res {
                Ok(Some(url)) => url,
                Ok(None) => return,
                Err(e) => return log::warn!("owner avatar: {e:#}"),
            };
            this.update(cx, |this, cx| {
                if let Some(Load::Ready(c)) = this.collections.get_mut(&key) {
                    c.avatar = Some(url);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Artist avatar + "More by" row for an album page; failures are ignored.
    fn load_album_extras(&mut self, key: String, album_id: String, artist_id: String, cx: &mut Context<Self>) {
        let api = self.api.clone();
        let social = self.social.clone();
        cx.spawn(async move |this, cx| {
            let res = rt::run({
                let artist_id = artist_id.clone();
                async move {
                    // Spotify's own API first, like the artist page: the Web API's
                    // artist albums call fails for this app.
                    match crate::pathfinder::artist_overview(&social, &artist_id).await {
                        Ok(o) => anyhow::Ok((Some(o.artist), o.albums)),
                        Err(e) => {
                            log::warn!("album extras via pathfinder: {e:#}; using the Web API");
                            let (info, albums) =
                                tokio::join!(api.artist_info(&artist_id), api.artist_albums(&artist_id, 10));
                            if let Err(e) = &albums {
                                log::warn!("album extras: artist albums: {e:#}");
                            }
                            anyhow::Ok((info.ok(), albums.unwrap_or_default()))
                        }
                    }
                }
            })
            .await;
            let Ok((info, albums)) = res else { return };
            this.update(cx, |this, cx| {
                if let Some(Load::Ready(c)) = this.collections.get_mut(&key) {
                    c.avatar = info.and_then(|a| pick_image(&a.images, 64));
                    c.more_by = dedupe_albums(albums)
                        .iter()
                        .filter(|a| a.id != album_id)
                        .take(20)
                        // Spotify's "More by" cards show just the year under the title.
                        .map(|a| Tile {
                            subtitle: a.release_date.as_deref().map(|d| d.get(..4).unwrap_or(d)).unwrap_or("").to_string().into(),
                            ..Tile::album(a)
                        })
                        .collect();
                    // The list caches item heights: re-measure the footer now the shelf is in.
                    let n = c.tracks.len();
                    c.list.splice(n + 1..n + 2, 1);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ------------------------------------------------------------- search

    pub fn set_search_query(&mut self, q: String, cx: &mut Context<Self>) {
        self.search_query = q;
        self.search_seq += 1;
        let seq = self.search_seq;
        let q = self.search_query.trim().to_string();
        if q.is_empty() {
            self.search = None;
            cx.notify();
            return;
        }
        let api = self.api.clone();
        let social = self.social.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let stale = this.update(cx, |this, _| this.search_seq != seq).unwrap_or(true);
            if stale {
                return;
            }
            this.update(cx, |this, cx| {
                if !matches!(this.search, Some(Load::Ready(_))) {
                    this.search = Some(Load::Loading);
                }
                cx.notify();
            })
            .ok();
            let res = rt::run(async move {
                match crate::pathfinder::search(&social, &q).await {
                    Ok(r) => Ok(r),
                    Err(e) => {
                        log::warn!("search via pathfinder: {e:#}; using the Web API");
                        api.search(&q).await
                    }
                }
            })
            .await;
            this.update(cx, |this, cx| {
                if this.search_seq == seq {
                    this.search = Some(match res {
                        Ok(r) => Load::Ready(r),
                        Err(e) => Load::Failed(format!("{e:#}")),
                    });
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    // ----------------------------------------------------------- playback

    fn engine(&self) -> Option<&Arc<Engine>> {
        match &self.engine {
            EngineState::Ready(e) if !self.reconnecting => Some(e),
            _ => None,
        }
    }

    /// Play a route's tracks from the start (card play buttons).
    pub fn play_route(&mut self, route: &Route, cx: &mut Context<Self>) {
        if matches!(route, Route::Folder(_)) {
            return;
        }
        if self.playback.is_current_context(route) && self.playback.current().is_some() {
            self.toggle_play(cx);
            return;
        }
        if let Route::Artist(id) = route {
            if let Some(Load::Ready(page)) = self.artists.get(id) {
                let tracks = page.top.clone();
                let name = page.artist.name.clone().into();
                self.play_tracks(tracks, 0, Some((route.clone(), name)), cx);
            } else {
                self.ensure_loaded(route, true, cx);
            }
            return;
        }
        if let Route::Episode(id) = route {
            match self.episodes.get(id) {
                Some(Load::Ready(ep)) => {
                    let title = ep.name.clone().into();
                    self.play_tracks(vec![ep.clone()], 0, Some((route.clone(), title)), cx);
                }
                _ => self.ensure_loaded(route, true, cx),
            }
            return;
        }
        let Some(key) = route.collection_key() else { return };
        if let Some(Load::Ready(c)) = self.collections.get(&key) {
            let tracks = c.tracks.clone();
            let title = c.title.clone();
            let start = if self.playback.shuffle && !tracks.is_empty() {
                rand::random_range(0..tracks.len())
            } else {
                0
            };
            self.play_tracks(tracks, start, Some((route.clone(), title)), cx);
        } else {
            self.ensure_loaded(route, true, cx);
        }
    }

    pub fn play_tracks(
        &mut self,
        tracks: Vec<Track>,
        start: usize,
        context: Option<(Route, SharedString)>,
        cx: &mut Context<Self>,
    ) {
        if tracks.is_empty() {
            return;
        }
        let pb = &mut self.playback;
        pb.queue = tracks;
        pb.from_queue = None;
        pb.context = context;
        pb.order = (0..pb.queue.len()).collect();
        if pb.shuffle {
            shuffle_keep_first(&mut pb.order, start);
            pb.pos = Some(0);
        } else {
            pb.pos = Some(start.min(pb.queue.len() - 1));
        }
        self.load_current(true, cx);
    }

    fn load_current(&mut self, play: bool, cx: &mut Context<Self>) {
        let Some(track) = self.playback.current().cloned() else { return };
        if play {
            crate::mark_each("track requested");
        }
        // Episodes pick up where you left off, as in Spotify.
        let start = track.episode.as_ref().filter(|e| !e.fully_played).map_or(0, |e| e.resume_ms);
        self.playback.set_position(start, false);
        self.playback.playing = play;
        if let Some(engine) = self.engine() {
            engine.load(&track.uri, play, start as u32);
        }
        cx.notify();
    }

    pub fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.playback.current().is_none() {
            return;
        }
        let pos = self.playback.position_ms();
        let Some(engine) = self.engine().cloned() else { return };
        if self.playback.playing {
            engine.pause();
            self.playback.set_position(pos, false);
        } else {
            engine.play();
            self.playback.set_position(pos, true);
        }
        cx.notify();
    }

    pub fn next(&mut self, auto: bool, cx: &mut Context<Self>) {
        if auto && self.playback.repeat == Repeat::Track && self.playback.current().is_some() {
            self.load_current(true, cx);
            return;
        }
        match self.playback.advance(auto) {
            Advance::Play => self.load_current(true, cx),
            Advance::Paused => self.load_current(false, cx),
            Advance::Stop => {
                self.playback.set_position(0, false);
                cx.notify();
            }
            Advance::Nothing => {}
        }
    }

    pub fn previous(&mut self, cx: &mut Context<Self>) {
        if self.playback.current().is_none() {
            return;
        }
        if self.playback.position_ms() > 3000 || !self.playback.retreat() {
            self.seek_ms(0, cx);
            return;
        }
        self.load_current(true, cx);
    }

    // ---------------------------------------------------------- user queue

    pub fn add_to_queue(&mut self, track: Track, cx: &mut Context<Self>) {
        self.playback.user_queue.push_back(track);
        if self.playback.current().is_none() {
            self.next(false, cx);
        }
        cx.notify();
    }

    pub fn clear_user_queue(&mut self, cx: &mut Context<Self>) {
        self.playback.user_queue.clear();
        cx.notify();
    }

    pub fn jump_user_queue(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.playback.jump_user_queue(i) {
            self.load_current(true, cx);
        }
    }

    pub fn jump_order(&mut self, k: usize, cx: &mut Context<Self>) {
        if self.playback.jump_order(k) {
            self.load_current(true, cx);
        }
    }

    pub fn seek_ms(&mut self, ms: u64, cx: &mut Context<Self>) {
        if let Some(engine) = self.engine() {
            engine.seek(ms as u32);
        }
        let playing = self.playback.playing;
        self.playback.set_position(ms, playing);
        cx.notify();
    }

    pub fn seek_fraction(&mut self, f: f32, cx: &mut Context<Self>) {
        let Some(dur) = self.playback.current().map(|t| t.duration_ms) else { return };
        self.seek_ms((dur as f32 * f.clamp(0.0, 1.0)) as u64, cx);
    }

    pub fn set_volume(&mut self, v: f32, cx: &mut Context<Self>) {
        self.playback.volume = v.clamp(0.0, 1.0);
        self.playback.muted_from = None;
        if let Some(engine) = self.engine() {
            engine.set_volume(self.playback.volume);
        }
        cx.notify();
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        match self.playback.muted_from.take() {
            Some(prev) => self.set_volume(prev, cx),
            None => {
                let prev = self.playback.volume;
                self.set_volume(0.0, cx);
                self.playback.muted_from = Some(prev);
            }
        }
    }

    pub fn toggle_shuffle(&mut self, cx: &mut Context<Self>) {
        let on = !self.playback.shuffle;
        self.set_shuffle(on, cx);
        if let Some(e) = self.engine() {
            e.set_shuffle(on);
        }
    }

    /// Set shuffle, reordering what's left of the queue around the current track.
    fn set_shuffle(&mut self, on: bool, cx: &mut Context<Self>) {
        let pb = &mut self.playback;
        if pb.shuffle == on {
            return;
        }
        pb.shuffle = on;
        if let Some(p) = pb.pos {
            let current = pb.order[p];
            if pb.shuffle {
                pb.order = (0..pb.queue.len()).collect();
                shuffle_keep_first(&mut pb.order, current);
                pb.pos = Some(0);
            } else {
                pb.order = (0..pb.queue.len()).collect();
                pb.pos = Some(current);
            }
        }
        cx.notify();
    }

    pub fn cycle_repeat(&mut self, cx: &mut Context<Self>) {
        self.playback.repeat = match self.playback.repeat {
            Repeat::Off => Repeat::Context,
            Repeat::Context => Repeat::Track,
            Repeat::Track => Repeat::Off,
        };
        self.mirror_repeat();
        cx.notify();
    }

    /// Show Riff's repeat in Spotify's own apps.
    fn mirror_repeat(&self) {
        if let Some(e) = self.engine() {
            let r = self.playback.repeat;
            e.set_repeat(r == Repeat::Context, r == Repeat::Track);
        }
    }

    pub fn toggle_like(&mut self, track_id: String, cx: &mut Context<Self>) {
        // Episodes go to Your Episodes, not Liked Songs.
        if let Some(ep) = self.find_episode(&track_id) {
            self.toggle_save_episode(&ep, cx);
            return;
        }
        let save = !self.liked_ids.contains(&track_id);
        if save {
            self.liked_ids.insert(track_id.clone());
        } else {
            self.liked_ids.remove(&track_id);
        }
        // Liked Songs is stale now; refetch on next visit.
        if !matches!(self.route(), Route::Liked) {
            self.collections.remove("liked");
        }
        let api = self.api.clone();
        let id = track_id.clone();
        cx.spawn(async move |this, cx| {
            let res = rt::run(async move { api.set_saved(&id, save).await }).await;
            if let Err(err) = res {
                log::warn!("save track: {err:#}");
                this.update(cx, |this, cx| {
                    if save {
                        this.liked_ids.remove(&track_id);
                    } else {
                        this.liked_ids.insert(track_id);
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    fn on_player_event(&mut self, ev: PlayerEvent, cx: &mut Context<Self>) {
        let current_uri = self.playback.current().map(|t| t.uri.clone());
        let is_current = |id: &librespot_core::SpotifyUri| -> bool {
            match (id.to_uri(), current_uri.as_deref()) {
                (Ok(u), Some(c)) => u == c,
                _ => false,
            }
        };
        if matches!(ev, PlayerEvent::Playing { .. }) {
            crate::mark_each("track playing");
        }
        if crate::shot_play_uri().is_some() {
            match &ev {
                PlayerEvent::PositionChanged { position_ms, .. } if *position_ms > 3000 => {
                    crate::mark("position advanced")
                }
                PlayerEvent::Unavailable { track_id, .. } => {
                    log::error!("track unavailable: {:?}", track_id.to_uri())
                }
                _ => {}
            }
        }
        let unavailable = matches!(ev, PlayerEvent::Unavailable { .. });
        match ev {
            // A dead session makes every load fail; reconnect instead of skipping tracks.
            PlayerEvent::Unavailable { .. } if self.engine_session_dead() => {
                self.reconnect(cx);
                return;
            }
            PlayerEvent::Playing { track_id, position_ms, .. } if is_current(&track_id) => {
                self.play_notice = None;
                self.play_failures = 0;
                self.playback.set_position(position_ms as u64, true);
                self.note_played();
            }
            PlayerEvent::Paused { track_id, position_ms, .. } if is_current(&track_id) => {
                self.playback.set_position(position_ms as u64, false);
            }
            PlayerEvent::PositionCorrection { track_id, position_ms, .. }
            | PlayerEvent::PositionChanged { track_id, position_ms, .. }
            | PlayerEvent::Seeked { track_id, position_ms, .. }
                if is_current(&track_id) =>
            {
                let playing = self.playback.playing;
                self.playback.set_position(position_ms as u64, playing);
            }
            // Changed from another Spotify app while Riff plays.
            PlayerEvent::ShuffleChanged { shuffle } => {
                self.set_shuffle(shuffle, cx);
            }
            PlayerEvent::RepeatChanged { context, track } => {
                self.playback.repeat = if track {
                    Repeat::Track
                } else if context {
                    Repeat::Context
                } else {
                    Repeat::Off
                };
            }
            PlayerEvent::TimeToPreloadNextTrack { .. } => {
                if let (Some(next), Some(engine)) = (self.playback.next_track(), self.engine()) {
                    engine.preload(&next.uri);
                }
            }
            PlayerEvent::EndOfTrack { track_id, .. } | PlayerEvent::Unavailable { track_id, .. }
                if is_current(&track_id) =>
            {
                if unavailable {
                    self.play_notice = Some("Can't play this right now".into());
                    self.play_failures += 1;
                    if self.play_failures >= 3 {
                        // Three tracks in a row failing is not a bad track: Spotify is
                        // refusing audio keys to librespot players (librespot #1649).
                        let on_soloist = matches!(&self.engine, EngineState::Ready(e) if e.backend_name() == "soloist");
                        self.play_notice = Some(if on_soloist {
                            "Spotify can't play this right now".into()
                        } else {
                            "Playback needs Spotify Soloist: set it up in Settings (avatar menu)".into()
                        });
                        self.playback.set_position(0, false);
                        cx.notify();
                        return;
                    }
                }
                self.next(true, cx);
            }
            _ => return,
        }
        cx.notify();
    }

    /// Fetch follow state for the artists not known yet, in one request.
    pub fn ensure_following(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let mut ids: Vec<String> = ids.into_iter().filter(|id| !self.following.contains_key(id)).collect();
        ids.sort();
        ids.dedup();
        ids.truncate(50);
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            self.following.insert(id.clone(), None);
        }
        let api = self.api.clone();
        cx.spawn(async move |this, cx| {
            let ids2 = ids.clone();
            let res = rt::run(async move { api.following_many(&ids2).await }).await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(v) => {
                        for (id, f) in ids.iter().zip(v) {
                            this.following.insert(id.clone(), Some(f));
                        }
                    }
                    // Left as unknown (no button) rather than retried every frame.
                    Err(e) => log::warn!("follow state: {e:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Follow state for an artist; fetched on first use.
    pub fn artist_following(&mut self, artist_id: &str, cx: &mut Context<Self>) -> Option<bool> {
        if let Some(v) = self.following.get(artist_id) {
            return *v;
        }
        self.following.insert(artist_id.to_string(), None);
        let api = self.api.clone();
        let id = artist_id.to_string();
        cx.spawn(async move |this, cx| {
            let id2 = id.clone();
            let res = rt::run(async move { api.is_following_artist(&id2).await }).await;
            this.update(cx, |this, cx| {
                match res {
                    Ok(f) => {
                        this.following.insert(id, Some(f));
                    }
                    Err(e) => log::warn!("follow state: {e:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        None
    }

    pub fn toggle_follow(&mut self, artist_id: String, cx: &mut Context<Self>) {
        let Some(Some(now)) = self.following.get(&artist_id).copied() else { return };
        let follow = !now;
        self.following.insert(artist_id.clone(), Some(follow));
        cx.notify();
        let api = self.api.clone();
        cx.spawn(async move |this, cx| {
            let id = artist_id.clone();
            if let Err(e) = rt::run(async move { api.set_following_artist(&id, follow).await }).await {
                log::warn!("follow artist: {e:#}");
                this.update(cx, |this, cx| {
                    this.following.insert(artist_id, Some(now));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub fn is_liked(&self, track: &Track) -> bool {
        let set = if track.episode.is_some() { &self.saved_episode_ids } else { &self.liked_ids };
        track.id.as_ref().is_some_and(|id| set.contains(id))
    }

    /// The episode with this id, wherever it is shown or queued.
    fn find_episode(&self, id: &str) -> Option<Track> {
        let is = |t: &&Track| t.episode.is_some() && t.id.as_deref() == Some(id);
        self.playback
            .current()
            .into_iter()
            .chain(self.playback.queue.iter())
            .chain(self.playback.user_queue.iter())
            .chain(self.collections.values().filter_map(|c| match c {
                Load::Ready(c) => Some(c.tracks.iter()),
                _ => None,
            }).flatten())
            .chain(self.episodes.values().filter_map(|e| match e {
                Load::Ready(t) => Some(t),
                _ => None,
            }))
            .find(is)
            .cloned()
    }

    /// `size_pt`: the largest size it is drawn at, so it is decoded no bigger.
    pub fn image(&mut self, url: Option<&str>, size_pt: f32, cx: &mut Context<Self>) -> Option<Arc<gpui::RenderImage>> {
        let url = url?;
        self.images.update(cx, |images, cx| images.get(url, size_pt, cx))
    }

    /// The image and its fade-in opacity (0..1 over the first 220 ms after it
    /// loads). While any image is fading, the frame asks for another frame.
    pub fn image_faded(&mut self, url: Option<&str>, size_pt: f32, cx: &mut Context<Self>) -> Option<(Arc<gpui::RenderImage>, f32)> {
        let url = url?;
        let (img, age) = self.images.update(cx, |images, cx| images.get_faded(url, size_pt, cx))?;
        let t = (age.as_secs_f32() / 0.22).min(1.);
        if t < 1. {
            self.animating = true;
        }
        Some((img, 1. - (1. - t) * (1. - t)))
    }

    pub fn image_color(&self, url: Option<&str>, cx: &App) -> Option<gpui::Hsla> {
        url.and_then(|u| self.images.read(cx).color(u))
    }
}

fn shuffle_keep_first(order: &mut Vec<usize>, first: usize) {
    order.retain(|&i| i != first);
    order.shuffle(&mut rand::rng());
    order.insert(0, first);
}

fn build_home(
    library: &[Tile],
    saved_albums: &[Album],
    recent: Vec<Track>,
    top_artists: Vec<Artist>,
    top_tracks: Vec<Track>,
    made_for_you: &[Playlist],
    shows: &[Show],
) -> HomeData {
    // Recently played albums, de-duplicated, most recent first.
    let mut seen = HashSet::new();
    let mut recent_tiles = Vec::new();
    for t in &recent {
        if let Some(album) = &t.album {
            if let Some(id) = &album.id {
                if seen.insert(id.clone()) {
                    let artist = album.artists.first().map(|a| a.name.clone()).unwrap_or_else(|| t.artist_names());
                    recent_tiles.push(Tile {
                        title: album.name.clone().into(),
                        subtitle: artist.into(),
                        image: pick_image(&album.images, 300),
                        route: Route::Album(id.clone()),
                        kind: TileKind::Album,
                    });
                }
            }
        }
    }
    let mut shortcuts: Vec<Tile> = library.iter().take(5).cloned().collect();
    for t in recent_tiles.iter() {
        if shortcuts.len() >= 8 {
            break;
        }
        if !shortcuts.iter().any(|s| s.route == t.route) {
            shortcuts.push(t.clone());
        }
    }
    HomeData {
        shortcuts,
        recent: recent_tiles,
        top_artists: top_artists.iter().map(Tile::artist).collect(),
        top_tracks,
        your_playlists: library.iter().filter(|t| t.kind == TileKind::Playlist).cloned().collect(),
        saved_albums: saved_albums.iter().map(Tile::album).collect(),
        made_for_you: made_for_you.iter().map(Tile::mix).collect(),
        your_shows: shows.iter().map(Tile::show).collect(),
    }
}

/// Drop re-releases that share a name (regional/deluxe duplicates keep the first).
pub fn dedupe_albums(albums: Vec<Album>) -> Vec<Album> {
    let mut seen = HashSet::new();
    albums.into_iter().filter(|a| seen.insert(a.name.to_lowercase())).collect()
}

/// "2023-11-03" -> "November 3, 2023" (also handles year / year-month precision).
pub fn fmt_date_long(iso: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
        "November", "December",
    ];
    let parts: Vec<&str> = iso.split('-').collect();
    let month = |m: &str| m.parse::<usize>().ok().filter(|m| (1..=12).contains(m)).map(|m| MONTHS[m - 1]);
    match parts.as_slice() {
        [y, m, d] => match (month(m), d.parse::<u32>()) {
            (Some(m), Ok(d)) => format!("{m} {d}, {y}"),
            _ => iso.to_string(),
        },
        [y, m] => month(m).map(|m| format!("{m} {y}")).unwrap_or_else(|| iso.to_string()),
        _ => iso.to_string(),
    }
}

/// Spotify returns "(C) 2023 Label" / "(P) 2023 Label"; show the real symbols.
pub fn fmt_copyright(kind: &str, text: &str) -> String {
    let body = text
        .trim_start_matches("(C)")
        .trim_start_matches("(P)")
        .trim_start_matches('©')
        .trim_start_matches('℗')
        .trim();
    let sym = if kind == "P" { '℗' } else { '©' };
    format!("{sym} {body}")
}

/// Podcast-style length: "1 hr 32 min", "45 min".
pub fn fmt_episode_len(ms: u64) -> String {
    let min = (ms + 30_000) / 60_000;
    match (min / 60, min % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} hr"),
        (h, m) => format!("{h} hr {m} min"),
    }
}

/// Home's podcast rows when you pick the Podcasts chip: (heading, search).
const PODCAST_TOPICS: [(&str, &str); 6] = [
    ("Popular podcasts", "podcast"),
    ("Comedy", "comedy podcast"),
    ("Technology", "technology podcast"),
    ("Business", "business podcast"),
    ("True crime", "true crime"),
    ("News & politics", "news podcast"),
];

pub fn fmt_ms(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn fmt_total(ms: u64) -> String {
    let mins = ms / 60_000;
    if mins >= 60 {
        format!("{} hr {} min", mins / 60, mins % 60)
    } else {
        format!("{} min {} sec", mins, (ms / 1000) % 60)
    }
}

pub fn fmt_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Spotify's short episode date in search: "Jan 19" this year, "Mar 2025"
/// otherwise.
pub fn fmt_date_short(iso: &str, this_year: i32) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let parts: Vec<&str> = iso.get(..10).unwrap_or(iso).split('-').collect();
    let month = |m: &str| m.parse::<usize>().ok().filter(|m| (1..=12).contains(m)).map(|m| MONTHS[m - 1]);
    match parts.as_slice() {
        [y, m, d] => match (y.parse::<i32>(), month(m), d.parse::<u32>()) {
            (Ok(y), Some(m), Ok(d)) if y == this_year => format!("{m} {d}"),
            (Ok(y), Some(m), _) => format!("{m} {y}"),
            _ => iso.to_string(),
        },
        [y, m] => month(m).map(|m| format!("{m} {y}")).unwrap_or_else(|| iso.to_string()),
        _ => iso.to_string(),
    }
}

/// Spotify's episode date: the weekday for the past week ("Sunday"), else
/// "Jan 19" this year, "Mar 2025" before.
pub fn fmt_episode_date(iso: &str, today: chrono::NaiveDate) -> String {
    use chrono::Datelike;
    match chrono::NaiveDate::parse_from_str(iso.get(..10).unwrap_or(iso), "%Y-%m-%d") {
        Ok(d) if (0..7).contains(&(today - d).num_days()) => d.format("%A").to_string(),
        _ => fmt_date_short(iso, today.year()),
    }
}

pub fn fmt_date(iso: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let parts: Vec<&str> = iso.get(..10).unwrap_or(iso).split('-').collect();
    match parts.as_slice() {
        [y, m, d] => {
            let m: usize = m.parse().unwrap_or(1);
            let d: u32 = d.parse().unwrap_or(1);
            format!("{} {}, {}", MONTHS[(m.clamp(1, 12)) - 1], d, y)
        }
        _ => iso.to_string(),
    }
}

pub(crate) fn strip_html(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&#x27;", "'").replace("&quot;", "\"").replace("&#39;", "'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episode_lengths() {
        assert_eq!(fmt_episode_len(45 * 60_000), "45 min");
        assert_eq!(fmt_episode_len(60 * 60_000), "1 hr");
        assert_eq!(fmt_episode_len(92 * 60_000 + 10_000), "1 hr 32 min");
    }

    #[test]
    fn long_dates() {
        assert_eq!(fmt_date_long("2023-11-03"), "November 3, 2023");
        assert_eq!(fmt_date_long("2023-11"), "November 2023");
        assert_eq!(fmt_date_long("2023"), "2023");
    }

    #[test]
    fn copyright_symbols() {
        assert_eq!(fmt_copyright("C", "(C) 2023 Some Label"), "© 2023 Some Label");
        assert_eq!(fmt_copyright("P", "(P) 2023 Some Label"), "℗ 2023 Some Label");
        assert_eq!(fmt_copyright("P", "2020 X"), "℗ 2020 X");
    }

    fn t(n: &str) -> Track {
        Track {
            id: Some(n.into()),
            uri: format!("spotify:track:{n}"),
            name: n.into(),
            duration_ms: 1000,
            artists: Vec::new(),
            album: None,
            explicit: false,
            added_at: None,
            episode: None,
        }
    }

    fn pb(names: &[&str], pos: usize) -> Playback {
        let mut p = Playback::new();
        p.queue = names.iter().map(|n| t(n)).collect();
        p.order = (0..names.len()).collect();
        p.pos = Some(pos);
        p
    }

    fn cur(p: &Playback) -> String {
        p.current().unwrap().name.clone()
    }

    #[test]
    fn user_queue_plays_before_context_then_resumes() {
        let mut p = pb(&["a", "b", "c"], 0);
        p.user_queue.push_back(t("q1"));
        p.user_queue.push_back(t("q2"));
        assert_eq!(p.next_track().unwrap().name, "q1");
        assert_eq!(p.advance(false), Advance::Play);
        assert_eq!(cur(&p), "q1");
        assert_eq!(p.advance(true), Advance::Play);
        assert_eq!(cur(&p), "q2");
        assert_eq!(p.next_track().unwrap().name, "b");
        assert_eq!(p.advance(true), Advance::Play);
        assert_eq!(cur(&p), "b");
        assert!(p.from_queue.is_none());
    }

    #[test]
    fn previous_from_queue_returns_to_context_track() {
        let mut p = pb(&["a", "b"], 0);
        p.user_queue.push_back(t("q"));
        p.advance(false);
        assert!(p.retreat());
        assert_eq!(cur(&p), "a");
        assert!(!p.retreat());
    }

    #[test]
    fn end_of_context_behaviour() {
        let mut p = pb(&["a", "b"], 1);
        assert_eq!(p.advance(true), Advance::Stop);
        assert_eq!(cur(&p), "b");
        assert_eq!(p.advance(false), Advance::Paused);
        assert_eq!(cur(&p), "a");
        p.pos = Some(1);
        p.repeat = Repeat::Context;
        assert_eq!(p.next_track().unwrap().name, "a");
        assert_eq!(p.advance(true), Advance::Play);
        assert_eq!(cur(&p), "a");
    }

    #[test]
    fn queue_only_without_context() {
        let mut p = Playback::new();
        assert_eq!(p.advance(false), Advance::Nothing);
        p.user_queue.push_back(t("q"));
        assert_eq!(p.advance(false), Advance::Play);
        assert_eq!(cur(&p), "q");
        assert_eq!(p.advance(true), Advance::Nothing);
    }

    #[test]
    fn upcoming_follows_shuffled_order() {
        let mut p = pb(&["a", "b", "c", "d"], 0);
        p.order = vec![2, 0, 3, 1];
        let up: Vec<_> = p.upcoming(2).iter().map(|(_, t)| t.name.clone()).collect();
        assert_eq!(up, ["a", "d"]);
        assert_eq!(p.next_track().unwrap().name, "a");
        assert_eq!(p.upcoming(50)[0].0, 1);
    }

    #[test]
    fn jumps() {
        let mut p = pb(&["a", "b", "c"], 0);
        for n in ["q1", "q2", "q3"] {
            p.user_queue.push_back(t(n));
        }
        assert!(p.jump_user_queue(1));
        assert_eq!(cur(&p), "q2");
        assert_eq!(p.user_queue.len(), 1);
        assert!(p.jump_order(2));
        assert_eq!(cur(&p), "c");
        assert!(!p.jump_order(9));
    }
}

/// What the first screen needs, cached on disk so the next launch renders
/// immediately while fresh data loads.
#[derive(serde::Serialize, serde::Deserialize)]
struct Snapshot {
    me: Option<User>,
    playlists: Vec<Playlist>,
    albums: Vec<Album>,
    artists: Vec<Artist>,
    /// Older snapshots: plays without times. Newer ones fill `recent_plays`.
    #[serde(default)]
    recent: Vec<Track>,
    top_artists: Vec<Artist>,
    top_tracks: Vec<Track>,
    liked_count: Option<u32>,
    #[serde(default)]
    recent_plays: Vec<crate::history::Played>,
    /// Added later: older snapshot files don't have it.
    #[serde(default)]
    made_for_you: Vec<Playlist>,
    #[serde(default)]
    shows: Vec<Show>,
    #[serde(default)]
    episode_count: Option<u32>,
}

impl Snapshot {
    fn path() -> std::path::PathBuf {
        crate::auth::data_dir().join("snapshot.json")
    }
    fn load() -> Option<Self> {
        serde_json::from_slice(&std::fs::read(Self::path()).ok()?).ok()
    }
    fn save(&self) {
        if let Ok(bytes) = serde_json::to_vec(self) {
            let tmp = Self::path().with_extension("json.tmp");
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(tmp, Self::path());
            }
        }
    }
}

/// A playlist page: the Web API first, then Spotify's own API when the Web
/// API fails or sends no tracks, which it does for Spotify-made playlists
/// (Today's Top Hits and the like). The Web API's header is kept when it has
/// one, since its snapshot id is what keeps the disk cache valid.
async fn playlist_with_tracks(
    api: &crate::api::Api,
    social: &crate::social::Social,
    id: &str,
) -> anyhow::Result<(Playlist, Vec<Track>)> {
    let web = api.playlist(id).await;
    if matches!(&web, Ok((_, t)) if !t.is_empty()) {
        return web;
    }
    match crate::pathfinder::playlist_full(social, id, 10_000).await {
        Ok((own, tracks)) if !tracks.is_empty() => {
            let mut pl = match web {
                Ok((p, _)) => p,
                Err(e) => {
                    log::info!("playlist {id}: Web API failed ({e:#}); using Spotify's own API");
                    own
                }
            };
            pl.tracks = Some(crate::api::Count { total: Some(tracks.len() as u32) });
            crate::api::Api::cache_playlist(id, &pl, &tracks);
            Ok((pl, tracks))
        }
        Ok(_) => web,
        Err(e) => {
            log::warn!("playlist {id}: tracks via pathfinder: {e:#}");
            web
        }
    }
}
