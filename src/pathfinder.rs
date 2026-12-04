//! Spotify's own GraphQL API ("pathfinder"), the one its desktop and web apps
//! read for artist pages, search and Browse. The public Web API no longer
//! gives Development-mode apps artist followers, top tracks or browse
//! categories, and never had monthly listeners, play counts or concerts.
//!
//! Requests use the login5 token from the playback login (see social.rs) and
//! must carry a Spotify client User-Agent, or the server answers 403.
//! Queries are persisted: the server knows each by a hash, and the hashes
//! change when Spotify ships a new web player. When one stops working
//! ("PersistedQueryNotFound"), fresh hashes are read from the web player's
//! own scripts and saved next to the other app data.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use crate::api::{Album, Artist, Image, Playlist, SearchResults, Show, Track};
use crate::social::Social;

const URL: &str = "https://api-partner.spotify.com/pathfinder/v1/query";
const WEB_PLAYER: &str = "https://open.spotify.com/";
const CDN: &str = "https://open.spotifycdn.com/cdn/build/web-player/";
/// Lazy web player chunks that hold the search and browse queries.
const CHUNKS: &[&str] = &["xpui-routes-search", "browse-v2"];

/// Hashes as of December 2026, used until a refresh finds newer ones.
const DEFAULT_HASHES: &[(&str, &str)] = &[
    ("queryArtistOverview", "eafb1620d783ece118e72fbfede2b0064483e029d3c1aafafa1c2de0e25a89e7"),
    ("searchDesktop", "dd4baf2c2759133c5422531bda654eadd8363589991778e0496abb8b9d9a40bc"),
    ("browseAll", "dbd8b55e09a58afc52eab438bc228ba28fd72ac2f2148c6c26354980e4579001"),
    ("browsePage", "6725ed9af4252225fb94a93debf333e019889f1e2ee732642a3285d0f342ed2d"),
    ("fetchPlaylist", "9d10e82a075b6d371a5a8161fc8b1b802ca55971d52bb79d127a0251a432c57e"),
];

static HASHES: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
/// One refresh per run: a query that still fails after it is broken for
/// another reason, and the web player isn't fetched again.
static REFRESHED: AtomicBool = AtomicBool::new(false);

fn hashes_path() -> std::path::PathBuf {
    crate::auth::data_dir().join("pathfinder_hashes.json")
}

fn hash(op: &str) -> Option<String> {
    let mut slot = HASHES.lock().unwrap();
    let map = slot.get_or_insert_with(|| {
        let mut m: HashMap<String, String> =
            DEFAULT_HASHES.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        if let Some(saved) = std::fs::read(hashes_path())
            .ok()
            .and_then(|b| serde_json::from_slice::<HashMap<String, String>>(&b).ok())
        {
            m.extend(saved);
        }
        m
    });
    map.get(op).cloned()
}

/// Run a persisted query and return its `data`.
pub async fn query(social: &Social, op: &str, vars: Value) -> Result<Value> {
    let data = query_raw(social, op, vars).await?;
    let h = hash(op).unwrap_or_default();
    Ok(heal_shape(social, op, &h, data).await)
}

/// Rewrite a response from a hash Riff wasn't built against into the shape
/// its parsers know (see `heal`). Learns the rules once per hash.
async fn heal_shape(social: &Social, op: &str, h: &str, data: Value) -> Value {
    if DEFAULT_HASHES.iter().any(|(o, d)| *o == op && *d == h) {
        return data;
    }
    let rules = match crate::heal::rules_for(op, h) {
        Some(r) => r,
        None => {
            let Some(base) = crate::heal::baseline(op) else { return data };
            match query_once(social, op, &base.vars, h).await {
                Ok(fresh) => {
                    let (mut rules, ambiguous) = crate::heal::learn_with(&base.data, &fresh, None);
                    if ambiguous > 0 {
                        // Ties: ask the web player's code which of the tied
                        // fields it actually reads.
                        match web_player_js(social.http(), chunks_for(op)).await {
                            Ok(js) => {
                                let reads = js.iter().flat_map(|j| crate::heal::read_keys(j)).collect();
                                let (r, left) = crate::heal::learn_with(&base.data, &fresh, Some(&reads));
                                log::info!("pathfinder: web player broke {} of {ambiguous} ties", ambiguous - left);
                                rules = r;
                            }
                            Err(e) => log::warn!("pathfinder: couldn't read the web player: {e:#}"),
                        }
                    }
                    log::info!("pathfinder: {op} has a new shape; {} moved fields found", rules.len());
                    for r in &rules {
                        log::info!("pathfinder:   {} -> {}", r.from, r.to);
                    }
                    crate::heal::save_rules(op, h, rules.clone());
                    rules
                }
                Err(e) => {
                    log::warn!("pathfinder: couldn't fetch the {op} baseline: {e:#}");
                    return data;
                }
            }
        }
    };
    crate::heal::adapt(data, &rules)
}

async fn query_raw(social: &Social, op: &str, vars: Value) -> Result<Value> {
    let h = hash(op).ok_or_else(|| anyhow!("no hash for {op}"))?;
    match query_once(social, op, &vars, &h).await {
        Err(e) if e.to_string().contains("PersistedQueryNotFound") && !REFRESHED.swap(true, Ordering::SeqCst) => {
            log::info!("pathfinder: {op} hash is stale, reading new ones from the web player");
            match refresh_hashes(social.http()).await {
                Ok(n) => log::info!("pathfinder: found {n} query hashes"),
                Err(e) => log::warn!("pathfinder: hash refresh failed: {e:#}"),
            }
            let h = hash(op).ok_or_else(|| anyhow!("no hash for {op}"))?;
            query_once(social, op, &vars, &h).await
        }
        r => r,
    }
}

async fn query_once(social: &Social, op: &str, vars: &Value, hash: &str) -> Result<Value> {
    let token = social.token().await?;
    let ext = json!({ "persistedQuery": { "version": 1, "sha256Hash": hash } });
    let url = url::Url::parse_with_params(
        URL,
        &[("operationName", op), ("variables", &vars.to_string()), ("extensions", &ext.to_string())],
    )?;
    let resp = social.http().get(url).bearer_auth(token).send().await?;
    let status = resp.status();
    let body: Value = resp.json().await.map_err(|e| anyhow!("{op}: {status}: {e}"))?;
    if let Some(data) = body.get("data").filter(|d| !d.is_null()) {
        return Ok(data.clone());
    }
    let msg = body
        .pointer("/errors/0/message")
        .and_then(|m| m.as_str())
        .or_else(|| body.pointer("/error/message").and_then(|m| m.as_str()))
        .unwrap_or("no data");
    Err(anyhow!("{op}: {status}: {msg}"))
}

/// Read every `"name","query","<sha256>"` from the web player's main script
/// and the chunks that hold search and browse. Returns how many were found.
/// The web player's main script plus the named route chunks. Plain HTTP:
/// no browser runs.
async fn web_player_js(http: &reqwest::Client, chunks: &[&str]) -> Result<Vec<String>> {
    const BROWSER: &str =
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
    let get = |url: String| async move {
        let r = http.get(&url).header(reqwest::header::USER_AGENT, BROWSER).send().await?;
        if !r.status().is_success() {
            return Err(anyhow!("GET {url} -> {}", r.status()));
        }
        anyhow::Ok(r.text().await?)
    };
    let html = get(WEB_PLAYER.into()).await?;
    let main = find_main_script(&html).ok_or_else(|| anyhow!("web player script not found"))?;
    let js = get(main).await?;
    let mut out = Vec::new();
    for url in chunk_urls(&js, chunks) {
        match get(url).await {
            Ok(chunk) => out.push(chunk),
            Err(e) => log::warn!("pathfinder: {e:#}"),
        }
    }
    out.insert(0, js);
    Ok(out)
}

/// The route chunks whose code renders `op`'s response.
fn chunks_for(op: &str) -> &'static [&'static str] {
    match op {
        "queryArtistOverview" => &["xpui-routes-artist"],
        "searchDesktop" => &["xpui-routes-search"],
        "fetchPlaylist" => &["xpui-routes-playlist"],
        _ => &["browse-v2", "xpui-routes-search"],
    }
}

async fn refresh_hashes(http: &reqwest::Client) -> Result<usize> {
    let mut found = HashMap::new();
    for js in web_player_js(http, CHUNKS).await? {
        found.extend(scan_hashes(&js));
    }
    if found.is_empty() {
        return Err(anyhow!("no query hashes in the web player"));
    }
    let n = found.len();
    {
        let mut slot = HASHES.lock().unwrap();
        slot.get_or_insert_with(HashMap::new).extend(found.clone());
    }
    let _ = std::fs::write(hashes_path(), serde_json::to_vec_pretty(&found)?);
    Ok(n)
}

fn find_main_script(html: &str) -> Option<String> {
    let key = "/web-player/web-player.";
    let i = html.find(key)?;
    let start = html[..i].rfind('"')? + 1;
    let end = i + html[i..].find(".js")? + 3;
    Some(html[start..end].to_string())
}

/// Every `"name","query","hash"` in a script.
fn scan_hashes(js: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let pat = "\",\"query\",\"";
    let mut from = 0;
    while let Some(off) = js[from..].find(pat) {
        let at = from + off;
        from = at + pat.len();
        let Some(name_start) = js[..at].rfind('"') else { continue };
        let name = &js[name_start + 1..at];
        let hash = js.get(from..from + 64).unwrap_or("");
        if !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric())
            && hash.len() == 64
            && hash.chars().all(|c| c.is_ascii_hexdigit())
        {
            out.insert(name.to_string(), hash.to_string());
        }
    }
    out
}

/// URLs of named lazy chunks, from webpack's chunk map in the main script:
/// `.u=e=>""+(({12:"name",...})[e]||e)+"."+({12:"0a1b2c3d",...})[e]+".js"`.
fn chunk_urls(js: &str, wanted: &[&str]) -> Vec<String> {
    let Some(start) = js.find(".u=e=>\"\"+(({") else { return Vec::new() };
    let rest = &js[start + 12..];
    let Some(names_end) = rest.find("})[e]||e)") else { return Vec::new() };
    let names = pairs(&rest[..names_end]);
    let after = &rest[names_end..];
    let Some(h_start) = after.find("+\".\"+({") else { return Vec::new() };
    let after = &after[h_start + 7..];
    let Some(h_end) = after.find("})[e]") else { return Vec::new() };
    let hashes = pairs(&after[..h_end]);
    names
        .iter()
        .filter(|(_, n)| wanted.contains(&n.as_str()))
        .filter_map(|(id, n)| hashes.get(id).map(|h| format!("{CDN}{n}.{h}.js")))
        .collect()
}

fn pairs(s: &str) -> HashMap<String, String> {
    s.split(',')
        .filter_map(|kv| {
            let (k, v) = kv.split_once(':')?;
            Some((k.trim().to_string(), v.trim().trim_matches('"').to_string()))
        })
        .collect()
}

// ------------------------------------------------------------ parsing

fn at<'a>(v: &'a Value, path: &str) -> &'a Value {
    v.pointer(path).unwrap_or(&Value::Null)
}

fn text(v: &Value, path: &str) -> Option<String> {
    v.pointer(path).and_then(|x| x.as_str()).map(str::to_string)
}

fn sources(v: &Value) -> Vec<Image> {
    v.get("sources")
        .and_then(|s| s.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|i| {
                    Some(Image {
                        url: i.get("url")?.as_str()?.to_string(),
                        width: i.get("width").or_else(|| i.get("maxWidth")).and_then(|w| w.as_u64()).map(|w| w as u32),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn id_of(uri: &str) -> String {
    uri.rsplit(':').next().unwrap_or(uri).to_string()
}

fn items(v: &Value) -> &[Value] {
    v.get("items").and_then(|i| i.as_array()).map(|a| a.as_slice()).unwrap_or(&[])
}

/// Unwrap `{"__typename": "...ResponseWrapper", "data": {...}}`.
fn unwrap(v: &Value) -> &Value {
    match v.get("data") {
        Some(d) if d.is_object() && v.get("uri").is_none() => d,
        _ => v,
    }
}

fn artist_refs(v: &Value) -> Vec<Value> {
    items(v)
        .iter()
        .map(|a| {
            json!({
                "id": a.get("uri").and_then(|u| u.as_str()).map(id_of),
                "name": text(a, "/profile/name").unwrap_or_default(),
            })
        })
        .collect()
}

fn date(v: &Value) -> Option<String> {
    let y = v.get("year")?.as_u64()?;
    let m = v.get("month").and_then(|m| m.as_u64());
    let d = v.get("day").and_then(|d| d.as_u64());
    Some(match (m, d) {
        (Some(m), Some(d)) => format!("{y:04}-{m:02}-{d:02}"),
        (Some(m), None) => format!("{y:04}-{m:02}"),
        _ => format!("{y:04}"),
    })
}

pub fn track(t: &Value) -> Option<Track> {
    let t = unwrap(t);
    let uri = text(t, "/uri")?;
    let album = at(t, "/albumOfTrack");
    let v = json!({
        "id": id_of(&uri),
        "uri": uri,
        "name": text(t, "/name")?,
        // `duration` in search and artist pages, `trackDuration` in playlists.
        "duration_ms": at(t, "/duration/totalMilliseconds")
            .as_u64()
            .or_else(|| at(t, "/trackDuration/totalMilliseconds").as_u64())
            .unwrap_or(0),
        "artists": artist_refs(at(t, "/artists")),
        "album": album.get("uri").and_then(|u| u.as_str()).map(|u| json!({
            "id": id_of(u),
            "name": text(album, "/name").unwrap_or_default(),
            "images": sources(at(album, "/coverArt")).iter().map(|i| json!({"url": i.url, "width": i.width})).collect::<Vec<_>>(),
        })),
        "explicit": text(t, "/contentRating/label").as_deref() == Some("EXPLICIT"),
    });
    serde_json::from_value(v).ok()
}

pub fn artist(a: &Value) -> Option<Artist> {
    let a = unwrap(a);
    let uri = text(a, "/uri")?;
    let images: Vec<Value> =
        sources(at(a, "/visuals/avatarImage")).iter().map(|i| json!({"url": i.url, "width": i.width})).collect();
    serde_json::from_value(json!({
        "id": id_of(&uri),
        "name": text(a, "/profile/name")?,
        "images": images,
    }))
    .ok()
}

pub fn album(a: &Value) -> Option<Album> {
    let a = unwrap(a);
    let uri = text(a, "/uri")?;
    let kind = match text(a, "/type").unwrap_or_default().as_str() {
        "SINGLE" | "EP" => "single",
        "COMPILATION" => "compilation",
        _ => "album",
    };
    let images: Vec<Value> =
        sources(at(a, "/coverArt")).iter().map(|i| json!({"url": i.url, "width": i.width})).collect();
    serde_json::from_value(json!({
        "id": id_of(&uri),
        "name": text(a, "/name")?,
        "images": images,
        "artists": artist_refs(at(a, "/artists")),
        "release_date": date(at(a, "/date")),
        "album_type": kind,
        "label": text(a, "/label"),
    }))
    .ok()
}

pub fn playlist(p: &Value) -> Option<Playlist> {
    let p = unwrap(p);
    let uri = text(p, "/uri")?;
    let images: Vec<Value> = items(at(p, "/images"))
        .first()
        .map(sources)
        .unwrap_or_default()
        .iter()
        .map(|i| json!({"url": i.url, "width": i.width}))
        .collect();
    let owner = unwrap(at(p, "/ownerV2"));
    serde_json::from_value(json!({
        "id": id_of(&uri),
        "name": text(p, "/name")?,
        "description": text(p, "/description"),
        "images": images,
        "owner": {
            "id": text(owner, "/username").unwrap_or_default(),
            "display_name": text(owner, "/name"),
        },
    }))
    .ok()
}

pub fn show(s: &Value) -> Option<Show> {
    let s = unwrap(s);
    let uri = text(s, "/uri")?;
    let images: Vec<Value> =
        sources(at(s, "/coverArt")).iter().map(|i| json!({"url": i.url, "width": i.width})).collect();
    serde_json::from_value(json!({
        "id": id_of(&uri),
        "name": text(s, "/name")?,
        "publisher": text(s, "/publisher/name").unwrap_or_default(),
        "images": images,
    }))
    .ok()
}

pub fn episode(e: &Value) -> Option<Track> {
    let e = unwrap(e);
    let uri = text(e, "/uri")?;
    let show = show(at(e, "/podcastV2"));
    let images: Vec<Image> = sources(at(e, "/coverArt"));
    let v = json!({
        "id": id_of(&uri),
        "uri": uri,
        "name": text(e, "/name")?,
        "duration_ms": at(e, "/duration/totalMilliseconds").as_u64().unwrap_or(0),
        "description": text(e, "/description").unwrap_or_default(),
        "release_date": text(e, "/releaseDate/isoString").map(|d| d.chars().take(10).collect::<String>()),
        "images": images.iter().map(|i| json!({"url": i.url, "width": i.width})).collect::<Vec<_>>(),
        "explicit": text(e, "/contentRating/label").as_deref() == Some("EXPLICIT"),
        "resume_point": {
            "resume_position_ms": at(e, "/playedState/playPositionMilliseconds").as_u64().unwrap_or(0),
            "fully_played": text(e, "/playedState/state").as_deref() == Some("COMPLETED"),
        },
    });
    crate::api::episode_track(&v, show.as_ref())
}

// ------------------------------------------------------------ artist

#[derive(Clone, Debug)]
pub struct Concert {
    pub title: String,
    pub venue: String,
    pub city: String,
    /// `YYYY-MM-DD`.
    pub date: String,
    /// `HH:MM`, the venue's local time; empty when unknown.
    pub time: String,
    pub festival: bool,
}

/// A music video on the artist page.
#[derive(Clone, Debug)]
pub struct Video {
    pub title: String,
    pub artist: String,
    /// 16:9 still.
    pub image: Option<String>,
    /// What to play: the song the video belongs to (Riff plays audio only).
    pub track: Option<Track>,
}

/// The artist's pinned item ("Artist pick").
#[derive(Clone, Debug)]
pub struct ArtistPick {
    pub comment: String,
    pub title: String,
    /// "Playlist", "Album", ...
    pub subtitle: String,
    pub uri: String,
    pub background: Option<String>,
    pub thumbnail: Option<String>,
}

#[derive(Clone, Debug)]
pub struct City {
    pub city: String,
    pub country: String,
    pub listeners: u64,
}

#[derive(Clone, Debug)]
pub struct ArtistOverview {
    /// Avatar images and follower count filled in.
    pub artist: Artist,
    pub verified: bool,
    /// The wide banner photo, when the artist has one.
    pub header_image: Option<String>,
    pub monthly_listeners: u64,
    pub world_rank: u64,
    pub top: Vec<Track>,
    /// Play counts by track URI.
    pub playcounts: HashMap<String, u64>,
    pub popular: Vec<Album>,
    /// Albums, then singles and EPs, then compilations.
    pub albums: Vec<Album>,
    pub related: Vec<Artist>,
    pub concerts: Vec<Concert>,
    /// All upcoming concerts, of which `concerts` is the first page.
    pub concert_count: usize,
    pub cities: Vec<City>,
    pub bio: String,
    /// The biography as Spotify sends it: paragraphs on newlines, artist
    /// names as `<a href="spotify:artist:...">` links.
    pub bio_html: String,
    /// Facebook, Instagram, ...: (name, url).
    pub links: Vec<(String, String)>,
    pub videos: Vec<Video>,
    /// The photo on the About card.
    pub gallery_image: Option<String>,
    pub pick: Option<ArtistPick>,
    /// "Featuring <artist>": Spotify playlists the artist is on.
    pub featuring: Vec<Playlist>,
    pub discovered_on: Vec<Playlist>,
    /// "Artist Playlists": the artist's own playlists.
    pub playlists: Vec<Playlist>,
    pub appears_on: Vec<Album>,
}

/// The playlist owner's avatar (Spotify's header shows it before their
/// name). The web player reads it from fetchPlaylist's `ownerV2`; one item
/// is asked for since only the header fields are needed.
pub async fn playlist_owner_avatar(social: &Social, id: &str) -> Result<Option<String>> {
    let data = query(
        social,
        "fetchPlaylist",
        json!({
            "uri": format!("spotify:playlist:{id}"), "offset": 0, "limit": 1,
            "enableWatchFeedEntrypoint": false, "includeEpisodeContentRatingsV2": false,
        }),
    )
    .await?;
    Ok(parse_owner_avatar(&data))
}

fn parse_owner_avatar(data: &Value) -> Option<String> {
    crate::api::pick_image(&sources(at(data, "/playlistV2/ownerV2/data/avatar")), 64)
}

/// Rows per fetchPlaylist page (the web player asks for 25; 100 is accepted).
const PLAYLIST_PAGE: u64 = 100;

/// A playlist's header and every track from Spotify's own API. The Web API
/// returns no tracks for Spotify-made playlists (Today's Top Hits and the
/// like) for third-party apps, but the web player still reads them this way.
pub async fn playlist_full(social: &Social, id: &str, cap: u64) -> Result<(Playlist, Vec<Track>)> {
    use futures::StreamExt as _;
    let page = |offset: u64| {
        query(
            social,
            "fetchPlaylist",
            json!({
                "uri": format!("spotify:playlist:{id}"), "offset": offset, "limit": PLAYLIST_PAGE,
                "enableWatchFeedEntrypoint": false, "includeEpisodeContentRatingsV2": false,
            }),
        )
    };
    let first = page(0).await?;
    let pl = at(&first, "/playlistV2");
    let total = at(pl, "/content/totalCount").as_u64().unwrap_or(0).min(cap);
    let mut playlist = playlist_header(pl).ok_or_else(|| anyhow!("playlist {id} not found"))?;
    playlist.tracks = Some(crate::api::Count { total: Some(total as u32) });
    let mut tracks = playlist_rows(pl);
    let offsets: Vec<u64> = (PLAYLIST_PAGE..total).step_by(PLAYLIST_PAGE as usize).collect();
    let pages: Vec<Result<Value>> = futures::stream::iter(offsets).map(page).buffered(4).collect().await;
    for p in pages {
        tracks.extend(playlist_rows(at(&p?, "/playlistV2")));
    }
    Ok((playlist, tracks))
}

/// fetchPlaylist's header: name, cover, owner, saves.
fn playlist_header(pl: &Value) -> Option<Playlist> {
    let mut p = playlist(pl)?;
    p.followers = at(pl, "/followers").as_u64().map(|f| crate::api::Count { total: Some(f as u32) });
    Some(p)
}

/// The tracks (and episodes) of one fetchPlaylist page, with when each was
/// added. Rows Spotify can't resolve (local files, removed tracks) are skipped.
fn playlist_rows(pl: &Value) -> Vec<Track> {
    items(at(pl, "/content"))
        .iter()
        .filter_map(|row| {
            let item = at(row, "/itemV2");
            let mut t = match text(item, "/data/__typename").as_deref() {
                Some("Track") => track(item)?,
                Some("Episode") => episode(item)?,
                _ => return None,
            };
            t.added_at = text(row, "/addedAt/isoString");
            Some(t)
        })
        .collect()
}

pub async fn artist_overview(social: &Social, id: &str) -> Result<ArtistOverview> {
    let data = query(
        social,
        "queryArtistOverview",
        json!({ "uri": format!("spotify:artist:{id}"), "locale": "", "includePrerelease": true }),
    )
    .await?;
    parse_artist_overview(at(&data, "/artistUnion")).ok_or_else(|| anyhow!("artist {id} not found"))
}

fn parse_artist_overview(a: &Value) -> Option<ArtistOverview> {
    let mut me = artist(a)?;
    let followers = at(a, "/stats/followers").as_u64();
    me.followers = followers.map(|f| crate::api::Count { total: Some(f as u32) });
    let disco = at(a, "/discography");
    let mut top = Vec::new();
    let mut playcounts = HashMap::new();
    for it in items(at(disco, "/topTracks")) {
        let t = at(it, "/track");
        if let Some(tr) = track(t) {
            if let Some(n) = text(t, "/playcount").and_then(|p| p.parse::<u64>().ok()) {
                playcounts.insert(tr.uri.clone(), n);
            }
            top.push(tr);
        }
    }
    let releases = |key: &str| -> Vec<Album> {
        items(at(disco, key))
            .iter()
            .filter_map(|g| items(at(g, "/releases")).first().and_then(album))
            .collect()
    };
    let mut albums = releases("/albums");
    albums.extend(releases("/singles"));
    albums.extend(releases("/compilations"));
    let popular = items(at(disco, "/popularReleasesAlbums")).iter().filter_map(album).collect();
    // Two shapes seen: goods.events.concerts[] {venue, date} (older query)
    // and goods.concerts[].data {location, startDateIsoString}.
    let concert_list = if at(a, "/goods/concerts").is_object() { at(a, "/goods/concerts") } else { at(a, "/goods/events/concerts") };
    let concerts: Vec<Concert> = items(concert_list)
        .iter()
        .map(|c| {
            let c = unwrap(c);
            let iso = text(c, "/startDateIsoString").or_else(|| text(c, "/date/isoString")).unwrap_or_default();
            Concert {
                title: text(c, "/title").unwrap_or_default(),
                venue: text(c, "/location/name").or_else(|| text(c, "/venue/name")).unwrap_or_default(),
                city: text(c, "/location/city").or_else(|| text(c, "/venue/location/name")).unwrap_or_default(),
                date: iso.chars().take(10).collect(),
                time: iso.get(11..16).unwrap_or("").to_string(),
                festival: at(c, "/festival").as_bool().unwrap_or(false),
            }
        })
        .collect();
    let concert_count = at(concert_list, "/totalCount").as_u64().map(|n| n as usize).unwrap_or(concerts.len());
    let playlists_at = |path: &str| -> Vec<Playlist> { items(at(a, path)).iter().filter_map(playlist).collect() };
    let pin = at(a, "/profile/pinnedItem");
    let pick = text(pin, "/uri").map(|uri| ArtistPick {
        comment: text(pin, "/comment").unwrap_or_default(),
        title: text(pin, "/title").unwrap_or_default(),
        subtitle: text(pin, "/subtitle").unwrap_or_default(),
        uri,
        background: crate::api::pick_image(&sources(at(pin, "/backgroundImageV2/data")), 300),
        thumbnail: crate::api::pick_image(&sources(at(pin, "/thumbnailImage/data")), 64),
    });
    let cities = items(at(a, "/stats/topCities"))
        .iter()
        .map(|c| City {
            city: text(c, "/city").unwrap_or_default(),
            country: text(c, "/country").unwrap_or_default(),
            listeners: at(c, "/numberOfListeners").as_u64().unwrap_or(0),
        })
        .collect();
    Some(ArtistOverview {
        verified: at(a, "/profile/verified")
            .as_bool()
            .or_else(|| at(a, "/onPlatformReputationTrait/verification/isVerified").as_bool())
            .unwrap_or(false),
        header_image: crate::api::pick_image(&sources(at(a, "/visuals/headerImage")), 1000)
            .or_else(|| crate::api::pick_image(&sources(at(a, "/headerImage/data")), 1000)),
        monthly_listeners: at(a, "/stats/monthlyListeners").as_u64().unwrap_or(0),
        world_rank: at(a, "/stats/worldRank").as_u64().unwrap_or(0),
        top,
        playcounts,
        popular,
        albums,
        related: items(at(a, "/relatedContent/relatedArtists")).iter().filter_map(artist).collect(),
        concerts,
        concert_count,
        cities,
        gallery_image: items(at(a, "/visuals/gallery")).first().and_then(|g| crate::api::pick_image(&sources(g), 600)),
        pick,
        featuring: playlists_at("/relatedContent/featuringV2"),
        discovered_on: playlists_at("/relatedContent/discoveredOnV2"),
        playlists: playlists_at("/profile/playlistsV2"),
        appears_on: items(at(a, "/relatedContent/appearsOn"))
            .iter()
            .filter_map(|g| items(at(g, "/releases")).first().and_then(album))
            .collect(),
        bio: text(a, "/profile/biography/text").map(|b| crate::social::clean_bio(&b)).unwrap_or_default(),
        bio_html: text(a, "/profile/biography/text").unwrap_or_default(),
        links: items(at(a, "/profile/externalLinks"))
            .iter()
            .filter_map(|l| Some((text(l, "/name")?, text(l, "/url")?)))
            .collect(),
        videos: items(at(a, "/relatedMusicVideos"))
            .iter()
            .filter_map(|v| {
                let v = unwrap(v);
                text(v, "/uri")?;
                let song = track(v).map(|mut t| {
                    if let Some(audio) = text(v, "/associationsV3/audioAssociations/items/0/trackAudio/_uri") {
                        t.id = Some(id_of(&audio));
                        t.uri = audio;
                    }
                    t
                });
                Some(Video {
                    title: text(v, "/name").unwrap_or_default(),
                    artist: items(at(v, "/artists")).iter().filter_map(|a| text(a, "/profile/name")).collect::<Vec<_>>().join(", "),
                    image: crate::api::pick_image(&sources(at(v, "/albumOfTrack/coverArt")), 400),
                    track: song,
                })
            })
            .collect(),
        artist: me,
    })
}

// ------------------------------------------------------------ search

pub async fn search(social: &Social, q: &str) -> Result<SearchResults> {
    let data = query(
        social,
        "searchDesktop",
        json!({
            "searchTerm": q,
            "offset": 0,
            "limit": 20,
            "numberOfTopResults": 5,
            "includeAudiobooks": true,
            "includePreReleases": false,
            "includeAuthors": false,
            "includeEpisodeContentRatingsV2": false,
            "includeArtistHasConcertsField": false,
            "includeLocalConcertsField": false,
        }),
    )
    .await?;
    Ok(parse_search(at(&data, "/searchV2")))
}

fn parse_search(s: &Value) -> SearchResults {
    SearchResults {
        tracks: items(at(s, "/tracksV2")).iter().filter_map(|i| track(at(i, "/item"))).collect(),
        artists: items(at(s, "/artists")).iter().filter_map(artist).collect(),
        albums: items(at(s, "/albumsV2")).iter().filter_map(album).collect(),
        playlists: items(at(s, "/playlists")).iter().filter_map(playlist).collect(),
        shows: items(at(s, "/podcasts")).iter().filter_map(show).collect(),
        episodes: items(at(s, "/episodes")).iter().filter_map(episode).collect(),
        audiobooks: items(at(s, "/audiobooks")).iter().filter_map(audiobook).collect(),
        genres: items(at(s, "/genres")).iter().filter_map(genre).collect(),
        chip_order: items(at(s, "/chipOrder")).iter().filter_map(|c| text(c, "/typeName")).collect(),
        top: at(s, "/topResultsV2/itemsV2").as_array().and_then(|a| a.iter().find_map(|i| top_hit(at(i, "/item")))),
        featured: at(s, "/topResultsV2/featured").as_array().map(|a| a.iter().filter_map(playlist).collect()).unwrap_or_default(),
        users: items(at(s, "/users")).iter().filter_map(user).collect(),
    }
}

/// A top-result item; section entities and unknown types are skipped.
fn top_hit(v: &Value) -> Option<crate::api::TopHit> {
    use crate::api::TopHit;
    let d = unwrap(v);
    match d.get("__typename")?.as_str()? {
        "Artist" => artist(d).map(TopHit::Artist),
        "Album" => album(d).map(TopHit::Album),
        "Playlist" => playlist(d).map(TopHit::Playlist),
        "Track" => track(d).map(TopHit::Track),
        "Podcast" => show(d).map(TopHit::Show),
        "Episode" => episode(d).map(TopHit::Episode),
        "Audiobook" => audiobook(d).map(TopHit::Audiobook),
        _ => None,
    }
}

/// A search-result profile (`spotify:user:...`).
fn user(u: &Value) -> Option<crate::api::User> {
    let u = unwrap(u);
    let uri = text(u, "/uri")?;
    Some(crate::api::User {
        id: id_of(&uri),
        display_name: text(u, "/displayName").or_else(|| text(u, "/name")),
        images: sources(at(u, "/avatar")),
    })
}

/// A search-result audiobook (`spotify:show:...`), as a show whose publisher
/// is its authors.
fn audiobook(a: &Value) -> Option<Show> {
    let a = unwrap(a);
    let uri = text(a, "/uri")?;
    let images: Vec<Value> =
        sources(at(a, "/coverArt")).iter().map(|i| json!({"url": i.url, "width": i.width})).collect();
    // `authorsV2` is a plain list; older responses had `authors: {items}`.
    let list = |v: &'_ Value| -> Vec<Value> { v.as_array().cloned().unwrap_or_else(|| items(v).to_vec()) };
    let mut authors: Vec<String> = list(at(a, "/authorsV2")).iter().filter_map(|x| text(x, "/name")).collect();
    if authors.is_empty() {
        authors = list(at(a, "/authors")).iter().filter_map(|x| text(x, "/name")).collect();
    }
    serde_json::from_value(json!({
        "id": id_of(&uri),
        "name": text(a, "/name")?,
        "publisher": authors.join(", "),
        "images": images,
    }))
    .ok()
}

/// A search-result genre. Its `spotify:genre:ID` opens as the browse page
/// `spotify:page:ID` (the web player's /genre/ID).
fn genre(g: &Value) -> Option<BrowseTile> {
    let g = unwrap(g);
    let id = id_of(&text(g, "/uri")?);
    Some(BrowseTile {
        title: text(g, "/name")?,
        image: crate::api::pick_image(&sources(at(g, "/image")), 200),
        color: hex(at(g, "/image/extractedColors/colorDark/hex")),
        uri: format!("spotify:page:{id}"),
    })
}

// ------------------------------------------------------------ browse

/// A "Browse all" tile, or a sub-category tile on a browse page.
#[derive(Clone, Debug)]
pub struct BrowseTile {
    pub title: String,
    pub image: Option<String>,
    /// `0xRRGGBB`.
    pub color: Option<u32>,
    /// `spotify:page:...`
    pub uri: String,
}

#[derive(Clone, Debug)]
pub enum Card {
    Playlist(Playlist),
    Album(Album),
    Artist(Artist),
    Show(Show),
    Episode(Track),
    Page(BrowseTile),
}

#[derive(Clone, Debug)]
pub struct Shelf {
    pub title: String,
    pub cards: Vec<Card>,
}

#[derive(Clone, Debug)]
pub struct BrowsePage {
    pub title: String,
    pub color: Option<u32>,
    pub shelves: Vec<Shelf>,
}

fn hex(v: &Value) -> Option<u32> {
    u32::from_str_radix(v.as_str()?.trim_start_matches('#'), 16).ok()
}

fn browse_tile(it: &Value) -> Option<BrowseTile> {
    let card = at(it, "/content/data/data/cardRepresentation");
    Some(BrowseTile {
        title: text(card, "/title/transformedLabel")?,
        image: crate::api::pick_image(&sources(at(card, "/artwork")), 200),
        color: hex(at(card, "/backgroundColor/hex")),
        uri: text(it, "/uri")?,
    })
}

fn card(it: &Value) -> Option<Card> {
    let content = at(it, "/content");
    let data = at(content, "/data");
    match data.get("__typename").and_then(|t| t.as_str())? {
        "Playlist" => playlist(data).map(Card::Playlist),
        "Album" => album(data).map(Card::Album),
        "Artist" => artist(data).map(Card::Artist),
        "Podcast" => show(data).map(Card::Show),
        "Episode" => episode(data).map(Card::Episode),
        "BrowseSectionContainer" => browse_tile(it).map(Card::Page),
        _ => None,
    }
}

pub async fn browse_all(social: &Social) -> Result<Vec<BrowseTile>> {
    let data = query(
        social,
        "browseAll",
        json!({
            "pagePagination": { "offset": 0, "limit": 10 },
            "sectionPagination": { "offset": 0, "limit": 99 },
            "browseEndUserIntegration": "INTEGRATION_DESKTOP",
        }),
    )
    .await?;
    Ok(items(at(&data, "/browseStart/sections"))
        .iter()
        .flat_map(|s| items(at(s, "/sectionItems")).iter().filter_map(browse_tile))
        .collect())
}

pub async fn browse_page(social: &Social, uri: &str) -> Result<BrowsePage> {
    let data = query(
        social,
        "browsePage",
        json!({
            "pagePagination": { "offset": 0, "limit": 20 },
            "sectionPagination": { "offset": 0, "limit": 20 },
            "uri": uri,
            "browseEndUserIntegration": "INTEGRATION_DESKTOP",
            "includeEpisodeContentRatingsV2": false,
        }),
    )
    .await?;
    let b = at(&data, "/browse");
    let shelves = items(at(b, "/sections"))
        .iter()
        .filter_map(|s| {
            let cards: Vec<Card> = items(at(s, "/sectionItems")).iter().filter_map(card).collect();
            (!cards.is_empty()).then(|| Shelf {
                title: text(s, "/data/title/transformedLabel").unwrap_or_default(),
                cards,
            })
        })
        .collect();
    Ok(BrowsePage {
        title: text(b, "/header/title/transformedLabel").unwrap_or_default(),
        color: hex(at(b, "/header/color/hex")),
        shelves,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_playlist_tracks() {
        let base = crate::heal::baseline("fetchPlaylist").unwrap();
        let pl = at(&base.data, "/playlistV2");
        let rows = playlist_rows(pl);
        assert_eq!(rows.len(), 1);
        let t = &rows[0];
        assert_eq!(t.name, "Api");
        assert_eq!(t.id.as_deref(), Some("4rzfv0JLZfVhOhbSQ8o5jZ"));
        assert_eq!(t.duration_ms, 376_000);
        assert_eq!(t.artists[0].name, "Odiseo");
        assert_eq!(t.album.as_ref().map(|a| a.name.as_str()), Some("Progressive Psy Trance Picks Vol.8"));
        assert_eq!(t.added_at.as_deref(), Some("2015-01-15T12:39:22Z"));
        let p = playlist_header(pl).unwrap();
        assert_eq!(p.id, "3cEYpjA9oz9GiPac4AsH4n");
        assert_eq!(p.followers.and_then(|f| f.total), Some(1457));
    }

    #[test]
    fn reads_the_playlist_owner_avatar() {
        let base = crate::heal::baseline("fetchPlaylist").unwrap();
        assert_eq!(
            parse_owner_avatar(&base.data).as_deref(),
            Some("https://i.scdn.co/image/ab67757000003b82f27f6f4cf4e8c0f50fb1bac6")
        );
        // Spotify's own playlists and users without a photo have no sources.
        let none = json!({ "playlistV2": { "ownerV2": { "data": { "avatar": null, "name": "x" } } } });
        assert_eq!(parse_owner_avatar(&none), None);
    }

    #[test]
    fn finds_hashes_and_chunks() {
        let js = r#"x=new P.l("browseAll","query","dbd8b55e09a58afc52eab438bc228ba28fd72ac2f2148c6c26354980e4579001",null);u.u=e=>""+(({12:"xpui-routes-search",13:"other"})[e]||e)+"."+({12:"0205293c",13:"aaaaaaaa"})[e]+".js""#;
        let h = scan_hashes(js);
        assert_eq!(h.get("browseAll").map(|s| &s[..4]), Some("dbd8"));
        assert_eq!(chunk_urls(js, CHUNKS), vec![format!("{CDN}xpui-routes-search.0205293c.js")]);
        let html = r#"<script src="https://open.spotifycdn.com/cdn/build/web-player/web-player.87e548b6.js"></script>"#;
        assert_eq!(
            find_main_script(html).as_deref(),
            Some("https://open.spotifycdn.com/cdn/build/web-player/web-player.87e548b6.js")
        );
    }

    #[test]
    fn parses_artist_overview() {
        let v = json!({
            "uri": "spotify:artist:A1",
            "profile": { "name": "The Band", "verified": true, "biography": { "text": "Formed in <b>2001</b>." } },
            "stats": { "followers": 7198496, "monthlyListeners": 17133294, "worldRank": 0,
                "topCities": { "items": [{ "city": "London", "country": "GB", "numberOfListeners": 297460 }] } },
            "visuals": { "avatarImage": { "sources": [{ "url": "a640", "width": 640 }] },
                "headerImage": { "sources": [{ "url": "h", "width": 2660 }] } },
            "discography": {
                "topTracks": { "items": [{ "track": {
                    "uri": "spotify:track:T1", "name": "Song", "playcount": "900559809",
                    "duration": { "totalMilliseconds": 309053 },
                    "contentRating": { "label": "EXPLICIT" },
                    "artists": { "items": [{ "uri": "spotify:artist:A1", "profile": { "name": "The Band" } }] },
                    "albumOfTrack": { "uri": "spotify:album:L1", "coverArt": { "sources": [{ "url": "c" }] } }
                } }] },
                "albums": { "items": [{ "releases": { "items": [{ "uri": "spotify:album:L1", "name": "LP", "type": "ALBUM", "date": { "year": 2020, "month": 4, "day": 10 } }] } }] },
                "singles": { "items": [{ "releases": { "items": [{ "uri": "spotify:album:S1", "name": "EP", "type": "EP", "date": { "year": 2021 } }] } }] },
                "popularReleasesAlbums": { "items": [{ "uri": "spotify:album:L1", "name": "LP", "type": "ALBUM" }] }
            },
            "goods": { "events": { "concerts": { "items": [{ "title": "The Band", "festival": false,
                "date": { "isoString": "2027-02-13T19:30+10:00" },
                "venue": { "name": "Arena", "location": { "name": "Brisbane" } } }] } } },
            "relatedContent": { "relatedArtists": { "items": [{ "uri": "spotify:artist:R1", "profile": { "name": "Other" } }] } }
        });
        let o = parse_artist_overview(&v).unwrap();
        assert_eq!(o.artist.name, "The Band");
        assert_eq!(o.artist.followers.as_ref().and_then(|f| f.total), Some(7198496));
        assert_eq!(o.monthly_listeners, 17133294);
        assert!(o.verified);
        assert_eq!(o.top.len(), 1);
        assert!(o.top[0].explicit);
        assert_eq!(o.top[0].album.as_ref().and_then(|a| a.id.as_deref()), Some("L1"));
        assert_eq!(o.playcounts.get("spotify:track:T1"), Some(&900559809));
        assert_eq!(o.albums.len(), 2);
        assert_eq!(o.albums[0].release_date.as_deref(), Some("2020-04-10"));
        assert_eq!(o.albums[1].album_type.as_deref(), Some("single"));
        assert_eq!(o.popular.len(), 1);
        assert_eq!(o.concerts[0].date, "2027-02-13");
        assert_eq!(o.concerts[0].time, "19:30");
        assert_eq!(o.concerts[0].city, "Brisbane");
        assert_eq!(o.cities[0].listeners, 297460);
        assert_eq!(o.related[0].id, "R1");
        assert_eq!(o.header_image.as_deref(), Some("h"));
        assert_eq!(o.bio, "Formed in 2001.");
    }

    #[test]
    fn parses_new_concert_shape() {
        let v = json!({ "uri": "spotify:artist:A1", "profile": { "name": "B" },
            "goods": { "concerts": { "totalCount": 14, "items": [{ "data": { "__typename": "ConcertV2", "festival": false,
                "location": { "city": "Brisbane", "name": "Arena" }, "startDateIsoString": "2027-02-13T19:30+10:00", "title": "B" } }] } } });
        let o = parse_artist_overview(&v).unwrap();
        assert_eq!((o.concerts[0].city.as_str(), o.concerts[0].venue.as_str(), o.concerts[0].time.as_str()), ("Brisbane", "Arena", "19:30"));
        assert_eq!(o.concert_count, 14);
    }

    #[test]
    fn parses_search_audiobooks_genres_and_chip_order() {
        let base = crate::heal::baseline("searchDesktop").unwrap();
        let r = parse_search(at(&base.data, "/searchV2"));
        assert!(!r.tracks.is_empty() && !r.artists.is_empty());
        let ab = &r.audiobooks[2];
        assert_eq!((ab.id.as_str(), ab.publisher.as_str()), ("1YxnjSNnonin2RyNE39tDj", "Allan Gallant, Bonnie Gallant"));
        assert!(ab.image(300).is_some());
        let g = &r.genres[0];
        assert_eq!((g.title.as_str(), g.uri.as_str(), g.color), ("Legends of Indie India", "spotify:page:0JQ5IMCbQBLp9FkSMVNua5", Some(0x104848)));
        assert_eq!(r.chip_order.first().map(String::as_str), Some("TRACKS"));
        assert!(r.chip_order.iter().any(|c| c == "AUDIOBOOKS"));
        assert!(matches!(&r.top, Some(crate::api::TopHit::Artist(a)) if a.id == "0epOFNiUfyON9EYx7Tpr6V"));
        assert_eq!(r.featured.len(), 6);
        assert_eq!(r.featured[0].name, "Alternative 00s");
        assert_eq!((r.users[0].id.as_str(), r.users[0].display_name.as_deref()), ("223ipihz6atyzhe7xaf2ckf4y", Some("Strokes")));
        assert!(!r.users[0].images.is_empty());
        // Old shapes: no audiobooks/genres/chipOrder keys, `authors: {items}`.
        let old = json!({ "tracksV2": { "items": [] },
            "audiobooks": { "items": [{ "data": { "uri": "spotify:show:B", "name": "Book",
                "authors": { "items": [{ "name": "Ann" }] } } }] } });
        let r = parse_search(&old);
        assert_eq!(r.audiobooks[0].publisher, "Ann");
        assert!(r.genres.is_empty() && r.chip_order.is_empty());
        assert!(parse_search(&json!({})).audiobooks.is_empty());
    }

    #[test]
    fn parses_browse_tile_and_cards() {
        let tile = json!({ "uri": "spotify:page:P1", "content": { "__typename": "BrowseSectionContainerWrapper",
            "data": { "__typename": "BrowseSectionContainer", "data": { "cardRepresentation": {
                "artwork": { "sources": [{ "url": "art", "width": 300 }] },
                "backgroundColor": { "hex": "#dc148c" }, "title": { "transformedLabel": "Music" } } } } } });
        let t = browse_tile(&tile).unwrap();
        assert_eq!((t.title.as_str(), t.color, t.uri.as_str()), ("Music", Some(0xdc148c), "spotify:page:P1"));
        let pl = json!({ "content": { "__typename": "PlaylistResponseWrapper", "data": { "__typename": "Playlist",
            "uri": "spotify:playlist:X", "name": "Hits", "images": { "items": [{ "sources": [{ "url": "i" }] }] },
            "ownerV2": { "data": { "__typename": "User", "name": "Spotify", "username": "spotify" } } } } });
        match card(&pl) {
            Some(Card::Playlist(p)) => {
                assert_eq!(p.id, "X");
                assert_eq!(p.owner.display_name.as_deref(), Some("Spotify"));
                assert_eq!(p.image(1).as_deref(), Some("i"));
            }
            other => panic!("{other:?}"),
        }
    }
}
