//! Spotify Web API client: the handful of endpoints the UI needs, with
//! hand-written models (only the fields we render).

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::auth::{TokenStore, WEB_CLIENT_ID, WEB_SCOPES, web_client_id};

const BASE: &str = "https://api.spotify.com/v1/";

#[derive(Clone, Debug, Deserialize, serde::Serialize, Default)]
pub struct Image {
    pub url: String,
    #[serde(default)]
    pub width: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize, Default)]
pub struct ArtistRef {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize, Default)]
pub struct AlbumRef {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub images: Vec<Image>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub album_type: Option<String>,
    #[serde(default)]
    pub artists: Vec<ArtistRef>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct Track {
    #[serde(default)]
    pub id: Option<String>,
    pub uri: String,
    pub name: String,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub artists: Vec<ArtistRef>,
    #[serde(default)]
    pub album: Option<AlbumRef>,
    #[serde(default)]
    pub explicit: bool,
    /// Not from the API: when the track was added to the playlist/library.
    #[serde(skip)]
    pub added_at: Option<String>,
    /// Set when this is a podcast episode (mapped into a Track so the queue,
    /// player bar and Now playing handle it like any song).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode: Option<EpisodeMeta>,
}

/// Podcast-only fields of an episode. Its show is the Track's single artist
/// (no id) and album (`album.id` stays None; `show_id` routes to the show).
#[derive(Clone, Debug, Deserialize, serde::Serialize, Default, PartialEq)]
pub struct EpisodeMeta {
    #[serde(default)]
    pub show_id: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub resume_ms: u64,
    #[serde(default)]
    pub fully_played: bool,
}

/// A podcast.
#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct Show {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub images: Vec<Image>,
    #[serde(default)]
    pub total_episodes: Option<u32>,
}

impl Show {
    pub fn image(&self, min_width: u32) -> Option<String> {
        pick_image(&self.images, min_width)
    }
}

/// An episode object (from any endpoint) as a Track. `show` fills in the
/// show when the object doesn't carry one (a show's own episode list).
pub fn episode_track(v: &Value, show: Option<&Show>) -> Option<Track> {
    if v.is_null() {
        return None;
    }
    let own_show: Option<Show> = v.get("show").and_then(|s| serde_json::from_value(s.clone()).ok());
    let show = own_show.as_ref().or(show);
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
    let mut images: Vec<Image> = v
        .get("images")
        .and_then(|i| serde_json::from_value(i.clone()).ok())
        .unwrap_or_default();
    if images.is_empty() {
        images = show.map(|s| s.images.clone()).unwrap_or_default();
    }
    let show_name = show.map(|s| s.name.clone()).unwrap_or_default();
    let resume = v.get("resume_point");
    Some(Track {
        id: s("id"),
        uri: s("uri")?,
        name: s("name")?,
        duration_ms: v.get("duration_ms").and_then(|d| d.as_u64()).unwrap_or(0),
        artists: vec![ArtistRef { id: None, name: show_name.clone() }],
        album: Some(AlbumRef {
            id: None,
            name: show_name,
            images,
            release_date: s("release_date"),
            album_type: Some("show".into()),
            artists: Vec::new(),
        }),
        explicit: v.get("explicit").and_then(|e| e.as_bool()).unwrap_or(false),
        added_at: None,
        episode: Some(EpisodeMeta {
            show_id: show.map(|s| s.id.clone()),
            description: s("html_description")
                .map(|h| html_to_text(&h))
                .filter(|d| !d.is_empty())
                .or_else(|| s("description"))
                .unwrap_or_default(),
            release_date: s("release_date"),
            resume_ms: resume.and_then(|r| r.get("resume_position_ms")).and_then(|x| x.as_u64()).unwrap_or(0),
            fully_played: resume.and_then(|r| r.get("fully_played")).and_then(|x| x.as_bool()).unwrap_or(false),
        }),
    })
}

impl Track {
    pub fn artist_names(&self) -> String {
        self.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
    }
    pub fn image(&self, min_width: u32) -> Option<String> {
        self.album.as_ref().and_then(|a| pick_image(&a.images, min_width))
    }
}

#[derive(Clone, Debug, Deserialize, serde::Serialize, Default)]
pub struct Owner {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize, Default)]
pub struct Count {
    #[serde(default)]
    pub total: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub images: Option<Vec<Image>>,
    #[serde(default)]
    pub owner: Owner,
    #[serde(default)]
    pub tracks: Option<Count>,
    #[serde(default)]
    pub items: Option<Count>,
    #[serde(default)]
    pub followers: Option<Count>,
    /// Changes whenever the track list does: validates the on-disk page cache.
    #[serde(default)]
    pub snapshot_id: Option<String>,
    #[serde(default)]
    pub public: Option<bool>,
    #[serde(default)]
    pub collaborative: bool,
}

impl Playlist {
    pub fn total(&self) -> Option<u32> {
        self.tracks.as_ref().and_then(|c| c.total).or(self.items.as_ref().and_then(|c| c.total))
    }
    pub fn image(&self, min_width: u32) -> Option<String> {
        self.images.as_ref().and_then(|i| pick_image(i, min_width))
    }
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct Artist {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub images: Vec<Image>,
    #[serde(default)]
    pub followers: Option<Count>,
    #[serde(default)]
    pub genres: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct Album {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub images: Vec<Image>,
    #[serde(default)]
    pub artists: Vec<ArtistRef>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub album_type: Option<String>,
    #[serde(default)]
    pub total_tracks: Option<u32>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub copyrights: Vec<Copyright>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize, Default)]
pub struct Copyright {
    #[serde(default)]
    pub text: String,
    /// "C" (copyright) or "P" (performance/phonographic).
    #[serde(default, rename = "type")]
    pub kind: String,
}

impl Album {
    pub fn as_ref(&self) -> AlbumRef {
        AlbumRef {
            id: Some(self.id.clone()),
            name: self.name.clone(),
            images: self.images.clone(),
            release_date: self.release_date.clone(),
            album_type: self.album_type.clone(),
            artists: self.artists.clone(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct User {
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub images: Vec<Image>,
}

/// A Spotify Connect device from `GET /v1/me/player/devices`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Device {
    /// Null for restricted devices, which can't be transferred to.
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    /// "Computer", "Smartphone", "Speaker", "TV", ...
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub is_active: bool,
}

impl Device {
    /// This app's own Connect device (the Soloist engine registers it as "Riff").
    pub fn is_this_device(&self) -> bool {
        self.name == crate::soloist::DEVICE_NAME
    }
}

/// Body of `PUT /v1/me/player`: move playback to `id` and keep playing.
pub fn transfer_body(id: &str) -> Value {
    serde_json::json!({ "device_ids": [id], "play": true })
}

/// `RIFF_FAKE_DEVICES=<json array>`, honoured only together with RIFF_SHOT:
/// headless UI tests get a device list without touching real playback.
fn fake_devices() -> Option<Vec<Device>> {
    std::env::var_os("RIFF_SHOT")?;
    serde_json::from_str(&std::env::var("RIFF_FAKE_DEVICES").ok()?).ok()
}

#[derive(Debug, Deserialize, serde::Serialize)]
pub struct Paging<T> {
    pub items: Vec<T>,
    #[serde(default)]
    pub next: Option<String>,
    #[serde(default)]
    pub total: Option<u32>,
}

#[derive(Debug, Default, Clone)]
pub struct SearchResults {
    pub tracks: Vec<Track>,
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    pub playlists: Vec<Playlist>,
    pub shows: Vec<Show>,
    pub episodes: Vec<Track>,
    /// Audiobooks are shows; `publisher` holds the authors.
    pub audiobooks: Vec<Show>,
    /// "Genres & Moods": browse pages (`spotify:page:...`).
    pub genres: Vec<crate::pathfinder::BrowseTile>,
    /// Spotify's chip order for this query (its `chipOrder` type names,
    /// e.g. "ARTISTS"); empty from the Web API.
    pub chip_order: Vec<String>,
    /// Spotify's own pick for the top result (`topResultsV2.itemsV2[0]`).
    pub top: Option<TopHit>,
    /// The "Featuring <artist>" shelf (`topResultsV2.featured`).
    pub featured: Vec<Playlist>,
    /// "Profiles": user accounts.
    pub users: Vec<User>,
}

/// What Spotify put in the top-result card.
#[derive(Debug, Clone)]
pub enum TopHit {
    Artist(Artist),
    Album(Album),
    Playlist(Playlist),
    Track(Track),
    Show(Show),
    Episode(Track),
    Audiobook(Show),
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct BrowseCategory {
    pub name: String,
    #[serde(default)]
    pub icons: Vec<Image>,
}

/// Smallest image at least `min_width` wide (falls back to the largest).
pub fn pick_image(images: &[Image], min_width: u32) -> Option<String> {
    let mut sorted: Vec<&Image> = images.iter().collect();
    sorted.sort_by_key(|i| i.width.unwrap_or(640));
    sorted
        .iter()
        .find(|i| i.width.unwrap_or(640) >= min_width)
        .or(sorted.last())
        .map(|i| i.url.clone())
}

#[derive(Clone)]
pub struct Api {
    http: reqwest::Client,
    tokens: Arc<TokenStore>,
    /// Set after a 429: every request waits until then, so paged fetches
    /// back off together instead of each retrying on its own.
    pause_until: Arc<parking_lot::Mutex<Option<std::time::Instant>>>,
    /// With your own client ID: the shared ID's saved login, used only where a
    /// Development-mode app is refused (tracks of playlists you don't own).
    shared: Option<Arc<TokenStore>>,
    /// Spotify can block a client ID for hours (429 with a long Retry-After).
    /// Until then every request goes through `shared` instead.
    own_blocked_until: Arc<parking_lot::Mutex<Option<std::time::Instant>>>,
    /// True while a client ID of your own (Development mode) is in use.
    own_id: bool,
}

impl Api {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .expect("http client");
        let tokens = Arc::new(TokenStore::new(web_client_id(), WEB_SCOPES, http.clone()));
        // Only an existing login: never start a browser login just for this.
        let shared = (web_client_id() != WEB_CLIENT_ID
            && crate::auth::data_dir().join(format!("{WEB_CLIENT_ID}_token.json")).exists())
        .then(|| Arc::new(TokenStore::new(WEB_CLIENT_ID, WEB_SCOPES, http.clone())));
        Self {
            http,
            tokens,
            pause_until: Arc::new(parking_lot::Mutex::new(None)),
            shared,
            own_id: web_client_id() != WEB_CLIENT_ID,
            own_blocked_until: Arc::new(parking_lot::Mutex::new(None)),
        }
    }

    /// An `Api` that uses the shared client ID's saved login, for what a
    /// Development-mode app is refused: Spotify-made playlists and search for
    /// them. `None` without that login (or when the shared ID is the one in use).
    fn shared_api(&self) -> Option<Api> {
        let shared = self.shared.clone()?;
        Some(Api {
            tokens: shared,
            shared: None,
            own_id: false,
            pause_until: Arc::new(parking_lot::Mutex::new(None)),
            ..self.clone()
        })
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub async fn ensure_login(&self) -> Result<()> {
        self.tokens.access_token().await.map(|_| ())
    }

    async fn send(&self, method: reqwest::Method, url: &str) -> Result<reqwest::Response> {
        self.send_body(method, url, None).await
    }

    async fn send_body(&self, method: reqwest::Method, url: &str, body: Option<&Value>) -> Result<reqwest::Response> {
        let url = if url.starts_with("http") { url.to_string() } else { format!("{BASE}{url}") };
        let mut attempt = 0;
        let mut throttled = 0;
        loop {
            if attempt >= 3 || throttled >= 8 {
                break;
            }
            let wait = self.pause_until.lock().map(|t| t.saturating_duration_since(std::time::Instant::now()));
            if let Some(w) = wait.filter(|w| !w.is_zero()) {
                tokio::time::sleep(w).await;
            }
            let blocked = self
                .own_blocked_until
                .lock()
                .is_some_and(|t| t > std::time::Instant::now());
            let token = match (&self.shared, blocked) {
                (Some(shared), true) => shared.access_token().await?,
                _ => self.tokens.access_token().await?,
            };
            let req = self.http.request(method.clone(), &url).bearer_auth(token);
            let req = match body {
                Some(b) => req.json(b),
                None => req.header("content-length", "0"),
            };
            let resp = req.send().await?;
            match resp.status().as_u16() {
                401 if attempt == 0 => {
                    attempt += 1;
                    self.tokens.invalidate().await
                }
                429 => {
                    let wait = resp
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<u64>().ok())
                        .unwrap_or(2);
                    // A long block on our own ID: switch to the shared login
                    // until it ends instead of waiting (it can last a day).
                    if wait > 60 && self.shared.is_some() && !blocked {
                        log::warn!("own client ID blocked by Spotify for {wait}s; using the shared ID until then");
                        *self.own_blocked_until.lock() =
                            Some(std::time::Instant::now() + Duration::from_secs(wait));
                        continue;
                    }
                    let wait = wait.min(10);
                    throttled += 1;
                    let until = std::time::Instant::now() + Duration::from_secs(wait);
                    let mut gate = self.pause_until.lock();
                    if gate.map_or(true, |g| g < until) {
                        log::warn!("timing: 429 on {url}, all requests pause {wait}s");
                        *gate = Some(until);
                    }
                }
                _ => {
                    if !resp.status().is_success() {
                        let status = resp.status();
                        let body = resp.text().await.unwrap_or_default();
                        return Err(anyhow!("{method} {url} -> {status}: {body}"));
                    }
                    return Ok(resp);
                }
            }
        }
        Err(anyhow!("{method} {url}: gave up after retries"))
    }

    async fn playlist_items(&self, id: &str) -> Result<Vec<Value>> {
        match self.get_all(&format!("playlists/{id}/tracks?limit=100"), 3000).await {
            Ok(v) => Ok(v),
            // Newer API naming.
            Err(_) => self.get_all(&format!("playlists/{id}/items?limit=100"), 3000).await,
        }
    }

    /// The artist's photo (~640 px), for Now playing's "About the artist".
    pub async fn artist_image(&self, id: &str) -> Result<Option<String>> {
        let a: Artist = self.get(&format!("artists/{id}")).await?;
        Ok(pick_image(&a.images, 600))
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        let resp = self.send(reqwest::Method::GET, url).await?;
        let bytes = resp.bytes().await?;
        serde_json::from_slice(&bytes).with_context(|| format!("decode {url}"))
    }

    /// Follow `next` links until exhausted or `cap` items collected.
    /// Fetch every page of an offset-paged endpoint, up to `cap` items. The
    /// first page gives the total; the rest are fetched concurrently.
    async fn get_all_raw(&self, first: &str, cap: usize) -> Result<Vec<Value>> {
        use futures::StreamExt as _;
        let first = if first.starts_with("http") { first.to_string() } else { format!("{BASE}{first}") };
        let page: Paging<Value> = self.get(&first).await?;
        let page_len = page.items.len();
        let mut out = page.items;
        let Some(total) = page.total.map(|t| (t as usize).min(cap)) else {
            // No total: fall back to following `next` links.
            let mut next = page.next;
            while let Some(url) = next {
                if out.len() >= cap {
                    break;
                }
                let p: Paging<Value> = self.get(&url).await?;
                out.extend(p.items);
                next = p.next;
            }
            return Ok(out);
        };
        if page.next.is_none() || page_len == 0 || total <= page_len {
            return Ok(out);
        }
        let base = url::Url::parse(&first)?;
        let start_offset = base
            .query_pairs()
            .find(|(k, _)| k == "offset")
            .and_then(|(_, v)| v.parse::<usize>().ok())
            .unwrap_or(0);
        let urls: Vec<String> = (start_offset + page_len..start_offset + total)
            .step_by(page_len)
            .map(|offset| {
                let mut u = base.clone();
                let pairs: Vec<(String, String)> = base
                    .query_pairs()
                    .filter(|(k, _)| k != "offset" && k != "limit")
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect();
                u.query_pairs_mut()
                    .clear()
                    .extend_pairs(pairs)
                    .append_pair("limit", &page_len.to_string())
                    .append_pair("offset", &offset.to_string());
                u.to_string()
            })
            .collect();
        let pages: Vec<Result<Paging<Value>>> = futures::stream::iter(urls)
            .map(|u| async move { self.get::<Paging<Value>>(&u).await })
            .buffered(4)
            .collect()
            .await;
        for p in pages {
            out.extend(p?.items);
        }
        out.truncate(cap);
        Ok(out)
    }

    /// Like `get_all_raw`, but skips entries that are null or don't decode
    /// (Spotify returns null items in saved lists) instead of failing the list.
    async fn get_all<T: DeserializeOwned>(&self, first: &str, cap: usize) -> Result<Vec<T>> {
        let raw = self.get_all_raw(first, cap).await?;
        let mut skipped = 0;
        let out: Vec<T> = raw
            .into_iter()
            .filter(|v| !v.is_null())
            .filter_map(|v| match serde_json::from_value(v) {
                Ok(t) => Some(t),
                Err(e) => {
                    skipped += 1;
                    log::debug!("{first}: skipped an item: {e}");
                    None
                }
            })
            .collect();
        if skipped > 0 {
            log::warn!("{first}: skipped {skipped} undecodable items");
        }
        Ok(out)
    }

    /// Number of saved tracks, without fetching them.
    pub async fn liked_count(&self) -> Result<u32> {
        let p: Paging<Value> = self.get("me/tracks?limit=1").await?;
        Ok(p.total.unwrap_or(0))
    }

    pub async fn me(&self) -> Result<User> {
        self.get("me").await
    }

    pub async fn my_playlists(&self) -> Result<Vec<Playlist>> {
        // Spotify sometimes returns null entries here.
        let raw: Vec<Value> = self.get_all("me/playlists?limit=50", 500).await?;
        Ok(raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
    }

    pub async fn saved_albums(&self) -> Result<Vec<Album>> {
        #[derive(Deserialize)]
        struct Saved {
            album: Album,
        }
        // (null entries and null albums are skipped by get_all)
        let saved: Vec<Saved> = self.get_all("me/albums?limit=50", 300).await?;
        Ok(saved.into_iter().map(|s| s.album).collect())
    }

    pub async fn followed_artists(&self) -> Result<Vec<Artist>> {
        #[derive(Deserialize)]
        struct Wrap {
            artists: Paging<Artist>,
        }
        let w: Wrap = self.get("me/following?type=artist&limit=50").await?;
        Ok(w.artists.items)
    }

    /// Liked tracks from the disk cache only (may be stale; validated later).
    pub async fn liked_tracks_cached() -> Option<Vec<Track>> {
        disk_cache_read::<CachedTracks>("liked").await.map(CachedTracks::into_tracks)
    }

    /// Every liked track. With a warm disk cache this costs one request (the
    /// first page): the cache is reused when the total and newest page match.
    pub async fn liked_tracks(&self) -> Result<Vec<Track>> {
        let cached: Option<CachedTracks> = disk_cache_read("liked").await;
        let first: Paging<Value> = self.get("me/tracks?limit=50").await?;
        let total = first.total.unwrap_or(0) as usize;
        if let Some(c) = cached {
            let fresh_head: Vec<Option<String>> = first
                .items
                .iter()
                .filter_map(|v| parse_item(v.clone()))
                .map(|t| t.id)
                .collect();
            let cached_head: Vec<Option<String>> = c.tracks.iter().take(fresh_head.len()).map(|t| t.id.clone()).collect();
            if c.tracks.len() == total && fresh_head == cached_head {
                crate::mark("liked: disk cache valid");
                return Ok(c.into_tracks());
            }
        }
        let raw: Vec<Value> = self.get_all("me/tracks?limit=50", 10_000).await?;
        let tracks: Vec<Track> = raw.into_iter().filter_map(parse_item).collect();
        disk_cache_write("liked", &CachedTracks::new(&tracks));
        Ok(tracks)
    }

    pub async fn playlist(&self, id: &str) -> Result<(Playlist, Vec<Track>)> {
        match self.playlist_fetch(id).await {
            // Your own (Development-mode) client ID gets 404 for Spotify-made
            // playlists and 403 for the tracks of other people's. Redo the
            // whole fetch with the shared ID's login, which has full access.
            Err(e) if self.own_id && is_refused(&e) => match self.shared_api() {
                Some(api) => {
                    log::info!("playlist {id}: own client ID refused ({e:#}), using the shared ID");
                    api.playlist_fetch(id).await
                }
                None => bail!(
                    "Spotify only lets your own client ID open playlists you own or collaborate on, \
                     not Spotify's own or other people's. To open them, clear the client ID in Settings."
                ),
            },
            r => r,
        }
    }

    async fn playlist_fetch(&self, id: &str) -> Result<(Playlist, Vec<Track>)> {
        let pl: Playlist = self
            .get(&format!("playlists/{id}?fields=id,name,description,images,owner,followers,snapshot_id,tracks.total"))
            .await?;
        let key = format!("playlist-{id}");
        if let (Some(snap), Some(c)) = (pl.snapshot_id.as_deref(), disk_cache_read::<CachedTracks>(&key).await) {
            if c.snapshot_id.as_deref() == Some(snap) {
                let mut c = c;
                if c.playlist.is_none() {
                    c.playlist = Some(pl.clone()); // upgrade an older cache file
                    disk_cache_write(&key, &c);
                }
                return Ok((pl, c.into_tracks()));
            }
        }
        let raw: Vec<Value> = self.playlist_items(id).await?;
        let tracks: Vec<Track> = raw.into_iter().filter_map(parse_item).collect();
        if pl.snapshot_id.is_some() {
            let mut c = CachedTracks::new(&tracks);
            c.snapshot_id = pl.snapshot_id.clone();
            c.playlist = Some(pl.clone());
            disk_cache_write(&key, &c);
        }
        Ok((pl, tracks))
    }

    /// Save a playlist page fetched some other way (Spotify's own API) to the
    /// disk cache, keyed by the Web API's snapshot when there is one.
    pub fn cache_playlist(id: &str, pl: &Playlist, tracks: &[Track]) {
        let mut c = CachedTracks::new(tracks);
        c.snapshot_id = pl.snapshot_id.clone();
        c.playlist = Some(pl.clone());
        disk_cache_write(&format!("playlist-{id}"), &c);
    }

    /// A playlist page from the disk cache only (may be stale; the network
    /// fetch that follows replaces it if the playlist changed).
    pub async fn playlist_cached(id: &str) -> Option<(Playlist, Vec<Track>)> {
        let c: CachedTracks = disk_cache_read(&format!("playlist-{id}")).await?;
        let pl = c.playlist.clone()?;
        Some((pl, c.into_tracks()))
    }

    pub async fn album(&self, id: &str) -> Result<(Album, Vec<Track>)> {
        // Albums are immutable: the disk copy never goes stale.
        let key = format!("album-{id}");
        if let Some(c) = disk_cache_read::<CachedAlbum>(&key).await {
            return Ok((c.album, c.tracks));
        }
        let (album, tracks) = self.album_fetch(id).await?;
        disk_cache_write(&key, &CachedAlbum { album: album.clone(), tracks: tracks.clone() });
        Ok((album, tracks))
    }

    async fn album_fetch(&self, id: &str) -> Result<(Album, Vec<Track>)> {
        #[derive(Deserialize)]
        struct Full {
            #[serde(flatten)]
            album: Album,
            tracks: Paging<Value>,
        }
        let full: Full = self.get(&format!("albums/{id}")).await?;
        let album_ref = full.album.as_ref();
        let mut items = full.tracks.items;
        if let Some(next) = full.tracks.next {
            items.extend(self.get_all::<Value>(&next, 500).await.unwrap_or_default());
        }
        let tracks = items
            .into_iter()
            .filter_map(|v| serde_json::from_value::<Track>(v).ok())
            .map(|mut t| {
                t.album = Some(album_ref.clone());
                t
            })
            .collect();
        Ok((full.album, tracks))
    }

    pub async fn artist(&self, id: &str) -> Result<(Artist, Vec<Track>, Vec<Album>, Vec<Artist>)> {
        let artist: Artist = self.get(&format!("artists/{id}")).await?;
        let (top, albums, related) =
            tokio::join!(self.artist_top_tracks(id), self.artist_albums(id, 50), self.related_artists(id));
        Ok((
            artist,
            top.unwrap_or_default(),
            albums.unwrap_or_default(),
            related.unwrap_or_default(),
        ))
    }

    /// A user's profile picture (the Web API's `users/{id}` images).
    pub async fn user_avatar(&self, id: &str) -> Result<Option<String>> {
        #[derive(Deserialize)]
        struct User {
            #[serde(default)]
            images: Vec<Image>,
        }
        Ok(pick_image(&self.get::<User>(&format!("users/{id}")).await?.images, 64))
    }

    pub async fn artist_info(&self, id: &str) -> Result<Artist> {
        self.get(&format!("artists/{id}")).await
    }

    async fn artist_top_tracks(&self, id: &str) -> Result<Vec<Track>> {
        #[derive(Deserialize)]
        struct Top {
            tracks: Vec<Track>,
        }
        Ok(self.get::<Top>(&format!("artists/{id}/top-tracks?market=from_token")).await?.tracks)
    }

    /// Albums and singles/EPs, newest first.
    pub async fn artist_albums(&self, id: &str, limit: u32) -> Result<Vec<Album>> {
        Ok(self
            .get::<Paging<Album>>(&format!("artists/{id}/albums?include_groups=album,single&limit={limit}"))
            .await?
            .items)
    }

    /// Deprecated by Spotify for new apps; callers ignore failure.
    pub async fn related_artists(&self, id: &str) -> Result<Vec<Artist>> {
        #[derive(Deserialize)]
        struct Rel {
            artists: Vec<Artist>,
        }
        Ok(self.get::<Rel>(&format!("artists/{id}/related-artists")).await?.artists)
    }

    /// The last 50 plays, newest first, with when each was played.
    pub async fn recently_played(&self) -> Result<Vec<crate::history::Played>> {
        let raw: Paging<Value> = self.get("me/player/recently-played?limit=50").await?;
        Ok(raw.items.into_iter().filter_map(parse_played).collect())
    }

    pub async fn top_artists(&self) -> Result<Vec<Artist>> {
        Ok(self.get::<Paging<Artist>>("me/top/artists?limit=20&time_range=short_term").await?.items)
    }

    pub async fn top_tracks(&self) -> Result<Vec<Track>> {
        Ok(self.get::<Paging<Track>>("me/top/tracks?limit=50&time_range=medium_term").await?.items)
    }

    /// Search. With a shared login it goes through that one, because only the
    /// shared ID's results include Spotify-made playlists (Daily Mix, ...).
    pub async fn search(&self, q: &str) -> Result<SearchResults> {
        if let Some(api) = self.shared_api() {
            match api.search_with(q, 10).await {
                Ok(r) => return Ok(r),
                Err(e) => log::warn!("search via the shared ID failed ({e:#}), using your own"),
            }
        }
        self.search_with(q, 10).await
    }

    async fn search_with(&self, q: &str, limit: u32) -> Result<SearchResults> {
        #[derive(Deserialize, Default)]
        struct Raw {
            #[serde(default)]
            tracks: Option<Paging<Value>>,
            #[serde(default)]
            artists: Option<Paging<Value>>,
            #[serde(default)]
            albums: Option<Paging<Value>>,
            #[serde(default)]
            playlists: Option<Paging<Value>>,
            #[serde(default)]
            shows: Option<Paging<Value>>,
            #[serde(default)]
            episodes: Option<Paging<Value>>,
        }
        fn items<T: DeserializeOwned>(p: Option<Paging<Value>>) -> Vec<T> {
            p.map(|p| p.items.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
                .unwrap_or_default()
        }
        let url = url::Url::parse_with_params(
            &format!("{BASE}search"),
            &[
                ("q", q),
                ("type", "track,artist,album,playlist,show,episode"),
                ("limit", &limit.to_string()),
                ("market", "from_token"),
            ],
        )?;
        let raw: Raw = self.get(url.as_str()).await?;
        Ok(SearchResults {
            tracks: items(raw.tracks),
            artists: items(raw.artists),
            albums: items(raw.albums),
            playlists: items(raw.playlists),
            shows: items(raw.shows),
            episodes: raw
                .episodes
                .map(|p| p.items.iter().filter_map(|v| episode_track(v, None)).collect())
                .unwrap_or_default(),
            ..Default::default()
        })
    }

    /// Spotify's personal mixes for the "Made For You" row, in Home order.
    /// Each is found by searching its name (only Spotify-owned hits count).
    /// Needs the shared ID: your own Development-mode ID never sees them, so
    /// without a shared login this is empty and makes no requests.
    pub async fn made_for_you(&self) -> Result<Vec<Playlist>> {
        let api = match self.shared_api() {
            Some(a) => a,
            None if self.own_id => return Ok(Vec::new()),
            None => self.clone(),
        };
        let results = futures::future::join_all(MADE_FOR_YOU_QUERIES.iter().map(|(_, searches)| {
            let api = &api;
            async move {
                let hits = futures::future::join_all(searches.iter().map(|q| api.search_playlists(q))).await;
                let mut all = Vec::new();
                let mut err = None;
                for h in hits {
                    match h {
                        Ok(v) => all.extend(v),
                        Err(e) => err = Some(e),
                    }
                }
                // Partial results are fine; fail only when nothing came back.
                match (all.is_empty(), err) {
                    (true, Some(e)) => Err(e),
                    _ => anyhow::Ok(all),
                }
            }
        }))
        .await;
        let mut ok = Vec::new();
        let mut last_err = None;
        for ((name, _), r) in MADE_FOR_YOU_QUERIES.iter().zip(results) {
            match r {
                Ok(items) => ok.push(pick_made_for_you(name, items)),
                Err(e) => {
                    log::warn!("made for you: search {name:?}: {e:#}");
                    last_err = Some(e);
                }
            }
        }
        match (ok.iter().all(Vec::is_empty), last_err) {
            (true, Some(e)) => Err(e),
            _ => Ok(dedupe_playlists(ok.into_iter().flatten().collect())),
        }
    }

    async fn search_playlists(&self, q: &str) -> Result<Vec<Playlist>> {
        #[derive(Deserialize)]
        struct Raw {
            playlists: Paging<Value>,
        }
        let url = url::Url::parse_with_params(&format!("{BASE}search"), &[("q", q), ("type", "playlist"), ("limit", "10")])?;
        let raw: Raw = self.get(url.as_str()).await?;
        Ok(raw.playlists.items.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
    }

    /// Browse categories (the "Browse all" tiles). May be restricted for
    /// some apps; callers fall back to a static list.
    pub async fn browse_categories(&self) -> Result<Vec<BrowseCategory>> {
        #[derive(Deserialize)]
        struct Wrap {
            categories: Paging<Value>,
        }
        let w: Wrap = self.get("browse/categories?limit=50").await?;
        Ok(w.categories
            .items
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect())
    }

    pub async fn set_saved(&self, track_id: &str, saved: bool) -> Result<()> {
        let method = if saved { reqwest::Method::PUT } else { reqwest::Method::DELETE };
        self.send(method, &format!("me/tracks?ids={track_id}")).await?;
        Ok(())
    }

    pub async fn is_following_artist(&self, artist_id: &str) -> Result<bool> {
        let v = self.following_many(&[artist_id.to_string()]).await?;
        Ok(v.first().copied().unwrap_or(false))
    }

    /// Follow state for several artists in one request (up to 50).
    /// Your own Development-mode client ID gets 403 here; the shared ID works.
    pub async fn following_many(&self, ids: &[String]) -> Result<Vec<bool>> {
        let url = format!("me/following/contains?type=artist&ids={}", ids.join(","));
        match self.get::<Vec<bool>>(&url).await {
            Err(e) if self.own_id && is_refused(&e) => match self.shared_api() {
                Some(api) => api.get(&url).await,
                None => Err(e),
            },
            r => r,
        }
    }

    pub async fn set_following_artist(&self, artist_id: &str, follow: bool) -> Result<()> {
        let method = if follow { reqwest::Method::PUT } else { reqwest::Method::DELETE };
        let url = format!("me/following?type=artist&ids={artist_id}");
        match self.send(method.clone(), &url).await {
            Err(e) if self.own_id && is_refused(&e) => match self.shared_api() {
                Some(api) => api.send(method, &url).await.map(|_| ()),
                None => Err(e),
            },
            r => r.map(|_| ()),
        }
    }

    pub async fn devices(&self) -> Result<Vec<Device>> {
        if let Some(d) = fake_devices() {
            return Ok(d);
        }
        #[derive(Deserialize)]
        struct Devices {
            #[serde(default)]
            devices: Vec<Device>,
        }
        Ok(self.get::<Devices>("me/player/devices").await?.devices)
    }

    /// Move playback to another device and start it there.
    pub async fn transfer_playback(&self, device_id: &str) -> Result<()> {
        if fake_devices().is_some() {
            return Ok(());
        }
        self.send_body(reqwest::Method::PUT, "me/player", Some(&transfer_body(device_id))).await?;
        Ok(())
    }

    /// Create an empty private playlist for the current user.
    pub async fn create_playlist(&self, user_id: &str, name: &str) -> Result<Playlist> {
        let body = serde_json::json!({ "name": name, "public": false });
        let resp = match self.send_body(reqwest::Method::POST, "me/playlists", Some(&body)).await {
            Ok(r) => r,
            // Older API surface: the user-scoped endpoint.
            Err(e) => {
                log::info!("create playlist via me/playlists failed ({e:#}); trying users/{{id}}/playlists");
                self.send_body(reqwest::Method::POST, &format!("users/{user_id}/playlists"), Some(&body)).await?
            }
        };
        let bytes = resp.bytes().await?;
        serde_json::from_slice(&bytes).context("decode created playlist")
    }

    // ------------------------------------------------------------ podcasts

    /// Shows you follow, most recently added first.
    pub async fn saved_shows(&self) -> Result<Vec<Show>> {
        let raw: Vec<Value> = self.get_all("me/shows?limit=50", 500).await?;
        Ok(raw
            .into_iter()
            .filter_map(|mut v| serde_json::from_value(v.get_mut("show")?.take()).ok())
            .collect())
    }

    /// How many episodes you saved, without fetching them.
    pub async fn saved_episode_count(&self) -> Result<u32> {
        let p: Paging<Value> = self.get("me/episodes?limit=1").await?;
        Ok(p.total.unwrap_or(0))
    }

    /// "Your Episodes": episodes you saved.
    pub async fn saved_episodes(&self) -> Result<Vec<Track>> {
        let raw: Vec<Value> = self.get_all("me/episodes?limit=50&market=from_token", 500).await?;
        Ok(raw
            .into_iter()
            .filter_map(|v| {
                let mut t = episode_track(v.get("episode")?, None)?;
                t.added_at = v.get("added_at").and_then(|a| a.as_str()).map(str::to_string);
                Some(t)
            })
            .collect())
    }

    /// A show and its newest episodes (up to 200; Spotify's app also pages).
    pub async fn show(&self, id: &str) -> Result<(Show, Vec<Track>)> {
        let show: Show = self.get(&format!("shows/{id}?market=from_token")).await?;
        let raw = self.get_all_raw(&format!("shows/{id}/episodes?limit=50&market=from_token"), 200).await?;
        let eps = raw.iter().filter_map(|v| episode_track(v, Some(&show))).collect();
        Ok((show, eps))
    }

    pub async fn episode(&self, id: &str) -> Result<Track> {
        let v: Value = self.get(&format!("episodes/{id}?market=from_token")).await?;
        episode_track(&v, None).context("decode episode")
    }

    /// Shows matching a query (Home's podcast rows).
    pub async fn search_shows(&self, q: &str, limit: u32) -> Result<Vec<Show>> {
        #[derive(Deserialize)]
        struct Raw {
            shows: Paging<Value>,
        }
        let url = url::Url::parse_with_params(
            &format!("{BASE}search"),
            &[("q", q), ("type", "show"), ("limit", &limit.to_string()), ("market", "from_token")],
        )?;
        let raw: Raw = self.get(url.as_str()).await?;
        Ok(raw.shows.items.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
    }

    pub async fn is_saved_show(&self, id: &str) -> Result<bool> {
        let v: Vec<bool> = self.get(&format!("me/shows/contains?ids={id}")).await?;
        Ok(v.first().copied().unwrap_or(false))
    }

    pub async fn set_saved_show(&self, id: &str, saved: bool) -> Result<()> {
        let method = if saved { reqwest::Method::PUT } else { reqwest::Method::DELETE };
        self.send(method, &format!("me/shows?ids={id}")).await?;
        Ok(())
    }

    pub async fn set_saved_album(&self, id: &str, saved: bool) -> Result<()> {
        let method = if saved { reqwest::Method::PUT } else { reqwest::Method::DELETE };
        self.send(method, &format!("me/albums?ids={id}")).await?;
        Ok(())
    }

    pub async fn set_followed_playlist(&self, id: &str, follow: bool) -> Result<()> {
        let method = if follow { reqwest::Method::PUT } else { reqwest::Method::DELETE };
        self.send(method, &format!("playlists/{id}/followers")).await?;
        Ok(())
    }

    /// Append items to a playlist (100 per request).
    pub async fn add_to_playlist(&self, id: &str, uris: &[String]) -> Result<()> {
        for chunk in uris.chunks(100) {
            let body = serde_json::json!({ "uris": chunk });
            self.send_body(reqwest::Method::POST, &format!("playlists/{id}/items"), Some(&body)).await?;
        }
        Ok(())
    }

    /// Remove every occurrence of an item from a playlist.
    pub async fn remove_from_playlist(&self, id: &str, uri: &str) -> Result<()> {
        let body = serde_json::json!({ "items": [{ "uri": uri }] });
        self.send_body(reqwest::Method::DELETE, &format!("playlists/{id}/items"), Some(&body)).await?;
        Ok(())
    }

    pub async fn set_playlist_public(&self, id: &str, public: bool) -> Result<()> {
        let body = serde_json::json!({ "public": public });
        self.send_body(reqwest::Method::PUT, &format!("playlists/{id}"), Some(&body)).await?;
        Ok(())
    }

    /// Rename a playlist and set (or clear) its description.
    pub async fn set_playlist_details(&self, id: &str, name: &str, description: &str) -> Result<()> {
        let body = serde_json::json!({ "name": name, "description": description });
        self.send_body(reqwest::Method::PUT, &format!("playlists/{id}"), Some(&body)).await?;
        Ok(())
    }

    /// Whether you follow a user (a profile's Follow button).
    pub async fn following_user(&self, user_id: &str) -> Result<bool> {
        let url = format!("me/following/contains?type=user&ids={user_id}");
        let v: Vec<bool> = match self.get::<Vec<bool>>(&url).await {
            Err(e) if self.own_id && is_refused(&e) => match self.shared_api() {
                Some(api) => api.get(&url).await?,
                None => return Err(e),
            },
            r => r?,
        };
        Ok(v.first().copied().unwrap_or(false))
    }

    pub async fn set_following_user(&self, user_id: &str, follow: bool) -> Result<()> {
        let method = if follow { reqwest::Method::PUT } else { reqwest::Method::DELETE };
        let url = format!("me/following?type=user&ids={user_id}");
        match self.send(method.clone(), &url).await {
            Err(e) if self.own_id && is_refused(&e) => match self.shared_api() {
                Some(api) => api.send(method, &url).await.map(|_| ()),
                None => Err(e),
            },
            r => r.map(|_| ()),
        }
    }

    pub async fn set_saved_episode(&self, id: &str, saved: bool) -> Result<()> {
        let method = if saved { reqwest::Method::PUT } else { reqwest::Method::DELETE };
        self.send(method, &format!("me/episodes?ids={id}")).await?;
        Ok(())
    }

    pub async fn image_bytes(&self, url: &str) -> Result<Vec<u8>> {
        Ok(self.http.get(url).send().await?.error_for_status()?.bytes().await?.to_vec())
    }
}

/// Episode show notes as plain text, keeping their paragraph and line breaks
/// (the plain `description` field runs every paragraph together).
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let Some(gt) = rest[lt..].find('>') else {
            rest = &rest[lt..];
            break;
        };
        let tag = rest[lt + 1..lt + gt].trim().to_ascii_lowercase();
        let name = tag.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("");
        match name {
            "br" => out.push('\n'),
            "p" | "div" | "ul" | "ol" if tag.starts_with('/') => out.push_str("\n\n"),
            "li" if !tag.starts_with('/') => out.push_str("\n• "),
            _ => {}
        }
        rest = &rest[lt + gt + 1..];
    }
    out.push_str(rest);
    let out = out
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ");
    // At most one blank line in a row.
    let mut text = String::new();
    let mut blank = 0;
    for line in out.lines().map(str::trim_end) {
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        text.push_str(line);
        text.push('\n');
    }
    text.trim().to_string()
}

/// Playlist / library items wrap the track (`track`, or `item` in newer API
/// responses) with `added_at`; episodes become episode Tracks, local files
/// are skipped.
/// A recently-played item: `{track, played_at}`.
fn parse_played(v: Value) -> Option<crate::history::Played> {
    let at_ms = v.get("played_at").and_then(|a| a.as_str()).and_then(crate::history::parse_played_at).unwrap_or(0);
    Some(crate::history::Played { at_ms, track: parse_item(v)? })
}

fn parse_item(mut v: Value) -> Option<Track> {
    let added_at = v.get("added_at").and_then(|a| a.as_str()).map(str::to_string);
    let inner = match v.get_mut("track") {
        Some(t) if !t.is_null() => t.take(),
        _ => v.get_mut("item")?.take(),
    };
    if inner.get("type").and_then(|t| t.as_str()) == Some("episode") {
        let mut t = episode_track(&inner, None)?;
        t.added_at = added_at;
        return Some(t);
    }
    if inner.get("is_local").and_then(|l| l.as_bool()) == Some(true) {
        return None;
    }
    let mut track: Track = serde_json::from_value(inner).ok()?;
    track.added_at = added_at;
    Some(track)
}

/// True when Spotify refused a playlist read the way a Development-mode app
/// is refused: 404 for Spotify-made playlists, 403 for other people's tracks.
fn is_refused(e: &anyhow::Error) -> bool {
    let s = format!("{e:#}");
    s.contains(" -> 403") || s.contains(" -> 404")
}

/// What to find, in the order the tiles appear on Home: (the name we pick by,
/// the searches that surface it). Search for "Daily Mix" alone often leaves out
/// Daily Mix 1, so it also searches "Daily Mix 1" and merges both.
const MADE_FOR_YOU_QUERIES: [(&str, &[&str]); 7] = [
    ("Daily Mix", &["Daily Mix", "Daily Mix 1"]),
    ("Discover Weekly", &["Discover Weekly"]),
    ("Release Radar", &["Release Radar"]),
    ("daylist", &["daylist"]),
    ("On Repeat", &["On Repeat"]),
    ("Repeat Rewind", &["Repeat Rewind"]),
    ("Your Top Songs", &["Your Top Songs"]),
];

/// The playlists a query is really after: Spotify-owned only, and only the
/// best name match (search also returns look-alikes such as "Repeat Rewind"
/// for "On Repeat" or other users' "Daily Mix" copies).
/// - "Daily Mix": every "Daily Mix N" (N up to 6), by number.
/// - "Your Top Songs": the newest "Your Top Songs 20xx".
/// - anything else: the playlist with exactly that name.
fn pick_made_for_you(query: &str, items: Vec<Playlist>) -> Vec<Playlist> {
    let q = query.to_lowercase();
    let mut mine: Vec<(u32, Playlist)> = items
        .into_iter()
        .filter(|p| p.owner.id == "spotify")
        .filter_map(|p| {
            let name = p.name.trim().to_lowercase();
            let rank = match q.as_str() {
                "daily mix" | "your top songs" => {
                    let n: u32 = name.strip_prefix(q.as_str())?.trim().parse().ok()?;
                    if q == "daily mix" && !(1..=6).contains(&n) {
                        return None;
                    }
                    if q == "your top songs" && !(2000..=2999).contains(&n) {
                        return None;
                    }
                    n
                }
                _ => (name == q).then_some(0)?,
            };
            Some((rank, p))
        })
        .collect();
    match q.as_str() {
        "daily mix" => {
            mine.sort_by_key(|(n, _)| *n); // stable: the first hit per number wins
            mine.dedup_by_key(|(n, _)| *n);
        }
        "your top songs" => {
            mine.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
            mine.truncate(1);
        }
        _ => mine.truncate(1),
    }
    mine.into_iter().map(|(_, p)| p).collect()
}

/// Drop repeated playlists (same id), keeping the first.
pub fn dedupe_playlists(items: Vec<Playlist>) -> Vec<Playlist> {
    let mut seen = std::collections::HashSet::new();
    items.into_iter().filter(|p| seen.insert(p.id.clone())).collect()
}

// ---- on-disk page cache (~/Library/Caches/riff/pages) ----

/// `added_at` is `serde(skip)` on Track (it is not API model data), so the
/// cache carries it alongside.
#[derive(serde::Serialize, Deserialize)]
struct CachedTracks {
    tracks: Vec<Track>,
    added: Vec<Option<String>>,
    #[serde(default)]
    snapshot_id: Option<String>,
    #[serde(default)]
    playlist: Option<Playlist>,
}

impl CachedTracks {
    fn new(tracks: &[Track]) -> Self {
        Self { tracks: tracks.to_vec(), added: tracks.iter().map(|t| t.added_at.clone()).collect(), snapshot_id: None, playlist: None }
    }
    fn into_tracks(mut self) -> Vec<Track> {
        for (t, a) in self.tracks.iter_mut().zip(self.added) {
            t.added_at = a;
        }
        self.tracks
    }
}

#[derive(serde::Serialize, Deserialize)]
struct CachedAlbum {
    album: Album,
    tracks: Vec<Track>,
}

fn disk_cache_path(key: &str) -> Option<std::path::PathBuf> {
    let safe: String = key.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    Some(dirs::cache_dir()?.join("riff").join("pages").join(format!("{safe}.json")))
}

async fn disk_cache_read<T: DeserializeOwned + Send + 'static>(key: &str) -> Option<T> {
    if std::env::var_os("RIFF_NO_SNAPSHOT").is_some() {
        return None;
    }
    let path = disk_cache_path(key)?;
    tokio::task::spawn_blocking(move || serde_json::from_slice(&std::fs::read(path).ok()?).ok())
        .await
        .ok()
        .flatten()
}

fn disk_cache_write<T: serde::Serialize>(key: &str, value: &T) {
    let Some(path) = disk_cache_path(key) else { return };
    let Ok(bytes) = serde_json::to_vec(value) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(tmp, path);
    }
}

#[cfg(test)]
mod device_tests {
    use super::*;

    #[test]
    fn parses_devices_response() {
        let json = r#"{"devices":[
            {"id":"abc","is_active":true,"is_restricted":false,"name":"Riff","type":"Computer","volume_percent":70},
            {"id":null,"is_active":false,"name":"Locked TV","type":"TV"}]}"#;
        #[derive(Deserialize)]
        struct R {
            devices: Vec<Device>,
        }
        let r: R = serde_json::from_str(json).unwrap();
        assert_eq!(r.devices.len(), 2);
        assert!(r.devices[0].is_active && r.devices[0].is_this_device());
        assert_eq!(r.devices[0].kind, "Computer");
        assert!(r.devices[1].id.is_none() && !r.devices[1].is_this_device());
    }

    #[test]
    fn transfer_body_plays_on_the_target() {
        assert_eq!(transfer_body("d1").to_string(), r#"{"device_ids":["d1"],"play":true}"#);
    }
}

#[cfg(test)]
mod made_for_you_tests {
    use super::*;

    fn pl(id: &str, name: &str, owner: &str) -> Playlist {
        Playlist {
            id: id.into(),
            name: name.into(),
            description: None,
            images: None,
            owner: Owner { id: owner.into(), display_name: None },
            tracks: None,
            items: None,
            followers: None,
            snapshot_id: None,
            public: None,
            collaborative: false,
        }
    }
    fn names(v: &[Playlist]) -> Vec<&str> {
        v.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn daily_mixes_are_ordered_and_only_spotifys() {
        let items = vec![
            pl("a3", "Daily Mix 3", "spotify"),
            pl("x1", "Daily Mix 1", "someone"),
            pl("a1", "Daily Mix 1", "spotify"),
            pl("a1b", "Daily Mix 1", "spotify"),
            pl("a2", "Daily Mix 2", "spotify"),
            pl("a9", "Daily Mix 9", "spotify"),
            pl("z", "Daily Mix Throwbacks", "spotify"),
        ];
        let got = pick_made_for_you("Daily Mix", items);
        assert_eq!(names(&got), ["Daily Mix 1", "Daily Mix 2", "Daily Mix 3"]);
        assert_eq!(got[0].id, "a1");
    }

    #[test]
    fn exact_name_beats_lookalikes() {
        let items = vec![
            pl("r", "Repeat Rewind", "spotify"),
            pl("f", "On Repeat", "someone"),
            pl("o", "On Repeat", "spotify"),
            pl("o2", "on repeat", "spotify"),
        ];
        let got = pick_made_for_you("On Repeat", items);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, "o");
        assert!(pick_made_for_you("daylist", vec![pl("d", "daylist", "other")]).is_empty());
    }

    #[test]
    fn top_songs_keeps_the_newest_year() {
        let items = vec![
            pl("a", "Your Top Songs 2023", "spotify"),
            pl("b", "Your Top Songs 2025", "spotify"),
            pl("c", "Your Top Songs 2024", "spotify"),
            pl("d", "Your Top Songs 2026", "someone"),
            pl("e", "Your Top Songs", "spotify"),
        ];
        let got = pick_made_for_you("Your Top Songs", items);
        assert_eq!(names(&got), ["Your Top Songs 2025"]);
    }

    #[test]
    fn queries_run_in_home_order_and_dedupe_by_id() {
        let order: Vec<&str> = MADE_FOR_YOU_QUERIES.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            order,
            ["Daily Mix", "Discover Weekly", "Release Radar", "daylist", "On Repeat", "Repeat Rewind", "Your Top Songs"]
        );
        // Daily Mix 1 only shows up when it is searched for by number.
        assert!(MADE_FOR_YOU_QUERIES[0].1.contains(&"Daily Mix 1"));
        let all = vec![pl("a", "Daily Mix 1", "spotify"), pl("b", "Release Radar", "spotify"), pl("a", "Daily Mix 1", "spotify")];
        assert_eq!(names(&dedupe_playlists(all)), ["Daily Mix 1", "Release Radar"]);
    }

    #[test]
    fn refusals_are_403_and_404_only() {
        assert!(is_refused(&anyhow!("GET playlists/x -> 404 Not Found: {{}}")));
        assert!(is_refused(&anyhow!("GET playlists/x/tracks -> 403 Forbidden: {{}}")));
        assert!(!is_refused(&anyhow!("GET playlists/x -> 429 Too Many Requests")));
        assert!(!is_refused(&anyhow!("GET playlists/x -> 500")));
    }

    #[test]
    fn episodes_become_tracks() {
        let show = Show {
            id: "s1".into(),
            name: "The Show".into(),
            publisher: "Pub".into(),
            description: String::new(),
            images: vec![Image { url: "show.jpg".into(), width: Some(640) }],
            total_episodes: None,
        };
        let v = serde_json::json!({
            "id": "e1", "uri": "spotify:episode:e1", "name": "Ep 1", "duration_ms": 3_600_000,
            "description": "About things", "release_date": "2026-11-30", "images": [],
            "resume_point": {"fully_played": false, "resume_position_ms": 600_000}
        });
        let t = episode_track(&v, Some(&show)).unwrap();
        assert_eq!(t.artist_names(), "The Show");
        assert_eq!(t.image(300).as_deref(), Some("show.jpg"));
        let ep = t.episode.unwrap();
        assert_eq!(ep.show_id.as_deref(), Some("s1"));
        assert_eq!(ep.resume_ms, 600_000);
        // A playlist item that is an episode is kept now.
        let item = serde_json::json!({"added_at": "2026-01-01", "track": {"type": "episode", "uri": "spotify:episode:e2",
            "name": "Ep 2", "show": {"id": "s2", "name": "Other"}}});
        let t = parse_item(item).unwrap();
        assert_eq!(t.artist_names(), "Other");
        assert_eq!(t.added_at.as_deref(), Some("2026-01-01"));
    }

    #[test]
    fn show_notes_keep_breaks() {
        let t = html_to_text("<p>Hi &amp; welcome</p><p>Links:<br/>a.com</p><ul><li>one</li><li>two</li></ul>");
        assert_eq!(t, "Hi & welcome\n\nLinks:\na.com\n\n• one\n• two");
    }
}
