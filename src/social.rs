//! What the public Web API doesn't offer: friend activity, song credits and
//! artist bios. These come from Spotify's own client endpoints, reached with a
//! login5 token from the saved playback login (the desktop client ID), the
//! same login librespot uses. Without that login these simply return errors.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use librespot_core::{Session, SpotifyUri, cache::Cache, config::SessionConfig};
use librespot_metadata::Metadata as _;
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::auth;

#[derive(Clone, Debug, Deserialize)]
pub struct Friend {
    pub timestamp: u64,
    /// Playing right now (the feed says so; older feeds only had timestamps).
    #[serde(default)]
    pub playing: bool,
    pub user: FriendUser,
    pub track: FriendTrack,
}

#[derive(Clone, Debug, Deserialize)]
pub struct FriendUser {
    pub uri: String,
    pub name: String,
    #[serde(rename = "imageUrl")]
    pub image_url: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct FriendTrack {
    pub uri: String,
    pub name: String,
    #[serde(rename = "imageUrl")]
    pub image_url: Option<String>,
    pub artist: Named,
    pub context: Option<Named>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Named {
    pub uri: String,
    pub name: String,
}

/// One person in a track's credits with all their roles, as Spotify's app
/// lists them ("A$AP Rocky — Main Artist • Producer").
#[derive(Clone, Debug)]
pub struct Credit {
    pub name: String,
    pub artist_uri: Option<String>,
    pub roles: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct LyricLine {
    pub start_ms: u64,
    pub words: String,
}

/// Client for Spotify's own endpoints. Some (lyrics) answer 403 to a request
/// without a user agent, so send one like Spotify's desktop app.
pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("Spotify/1.3.11 OSX/0 (Riff)")
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap_or_default()
}

pub struct Social {
    http: reqwest::Client,
    session: Mutex<Option<Session>>,
    /// Feed entries carry only URIs; names and images resolved once each.
    users: Mutex<HashMap<String, FriendUser>>,
    tracks: Mutex<HashMap<String, (String, Option<String>, Named, Named)>>,
    contexts: Mutex<HashMap<String, Option<String>>>,
}

impl Social {
    pub(crate) fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            session: Mutex::new(None),
            users: Mutex::new(HashMap::new()),
            tracks: Mutex::new(HashMap::new()),
            contexts: Mutex::new(HashMap::new()),
        }
    }

    /// A connected session from the cached playback credentials, made on first use.
    pub(crate) async fn session(&self) -> Result<Session> {
        let mut slot = self.session.lock().await;
        if let Some(s) = slot.as_ref().filter(|s| !s.is_invalid()) {
            return Ok(s.clone());
        }
        let cache = Cache::new(Some(auth::data_dir().join("librespot")), None, None, None)?;
        let creds = cache
            .credentials()
            .ok_or_else(|| anyhow!("no saved playback login"))?;
        let config = SessionConfig { client_id: auth::STREAM_CLIENT_ID.to_string(), ..Default::default() };
        let session = Session::new(config, Some(cache));
        tokio::time::timeout(Duration::from_secs(15), session.connect(creds, false))
            .await
            .context("connecting to Spotify timed out")??;
        *slot = Some(session.clone());
        Ok(session)
    }

    pub(crate) async fn token(&self) -> Result<String> {
        let session = self.session().await?;
        Ok(session.login5().auth_token().await?.access_token)
    }

    async fn get_json(&self, url: &str) -> Result<serde_json::Value> {
        let token = self.token().await?;
        let resp = self.http.get(url).bearer_auth(token).send().await?;
        let status = resp.status();
        if !status.is_success() {
            return Err(anyhow!("GET {url} -> {status}"));
        }
        Ok(resp.json().await?)
    }

    /// What friends are listening to, most recent first. This is the feed
    /// Spotify's own app reads (`listening-activity/v1/feed`); the old
    /// `presence-view/v1/buddylist` still answers but with days-old data.
    pub async fn friends(&self) -> Result<Vec<Friend>> {
        let token = self.token().await?;
        let resp = self
            .http
            .post("https://spclient.wg.spotify.com/listening-activity/v1/feed")
            .bearer_auth(token)
            .json(&serde_json::json!({}))
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            return Err(anyhow!("listening activity feed -> {status}"));
        }
        let v: serde_json::Value = resp.json().await?;
        let entries = parse_feed(&v);
        let friends = futures::future::join_all(entries.into_iter().map(|e| self.resolve(e))).await;
        let mut friends: Vec<Friend> = friends.into_iter().flatten().collect();
        friends.sort_by(|a, b| b.playing.cmp(&a.playing).then(b.timestamp.cmp(&a.timestamp)));
        Ok(friends)
    }

    async fn resolve(&self, e: FeedEntry) -> Option<Friend> {
        let user = self.user(&e.user_uri).await;
        let (name, image_url, artist, album) = self.track(&e.track_uri).await?;
        let context = match &e.context_uri {
            Some(c) if c != &e.track_uri => self.context_name(c).await.map(|name| Named { uri: c.clone(), name }),
            _ => None,
        }
        // Like Spotify's app: no (nameable) context means show the album.
        .or_else(|| (!album.name.is_empty()).then_some(album));
        Some(Friend {
            timestamp: e.timestamp,
            playing: e.playing,
            user,
            track: FriendTrack { uri: e.track_uri, name, image_url, artist, context },
        })
    }

    async fn user(&self, uri: &str) -> FriendUser {
        if let Some(u) = self.users.lock().await.get(uri) {
            return u.clone();
        }
        let id = uri.rsplit(':').next().unwrap_or(uri);
        let fallback = FriendUser { uri: uri.to_string(), name: id.to_string(), image_url: None };
        let user = match self
            .get_json(&format!(
                "https://spclient.wg.spotify.com/user-profile-view/v3/profile/{id}?playlist_limit=0&artist_limit=0&episode_limit=0"
            ))
            .await
        {
            Ok(v) => FriendUser {
                uri: uri.to_string(),
                name: v["name"].as_str().unwrap_or(id).to_string(),
                image_url: v["image_url"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
            },
            Err(e) => {
                log::warn!("friend profile {id}: {e:#}");
                return fallback; // not cached: retry next refresh
            }
        };
        self.users.lock().await.insert(uri.to_string(), user.clone());
        user
    }

    async fn track(&self, uri: &str) -> Option<(String, Option<String>, Named, Named)> {
        if let Some(t) = self.tracks.lock().await.get(uri) {
            return Some(t.clone());
        }
        let session = self.session().await.ok()?;
        let id = SpotifyUri::from_uri(uri).ok()?;
        let t = match librespot_metadata::Track::get(&session, &id).await {
            Ok(t) => t,
            Err(e) => {
                log::warn!("friend track {uri}: {e:#}");
                return None;
            }
        };
        let artist = t
            .artists
            .0
            .first()
            .map(|a| Named { uri: a.id.to_uri().unwrap_or_default(), name: a.name.clone() })
            .unwrap_or(Named { uri: String::new(), name: String::new() });
        let image = cover_url(&t.album.covers.0);
        let album = Named { uri: t.album.id.to_uri().unwrap_or_default(), name: t.album.name.clone() };
        let out = (t.name, image, artist, album);
        self.tracks.lock().await.insert(uri.to_string(), out.clone());
        Some(out)
    }

    /// Album, playlist or artist name for a context URI (None for others).
    async fn context_name(&self, uri: &str) -> Option<String> {
        if let Some(n) = self.contexts.lock().await.get(uri) {
            return n.clone();
        }
        let session = self.session().await.ok()?;
        let name = match SpotifyUri::from_uri(uri) {
            Ok(id) if uri.starts_with("spotify:album:") => {
                librespot_metadata::Album::get(&session, &id).await.ok().map(|a| a.name)
            }
            Ok(id) if uri.starts_with("spotify:playlist:") => {
                librespot_metadata::Playlist::get(&session, &id).await.ok().map(|p| p.attributes.name)
            }
            Ok(id) if uri.starts_with("spotify:artist:") => {
                librespot_metadata::Artist::get(&session, &id).await.ok().map(|a| a.name)
            }
            _ => None,
        }
        .filter(|n| !n.is_empty());
        self.contexts.lock().await.insert(uri.to_string(), name.clone());
        name
    }

    /// Performers, writers, producers… for a track.
    pub async fn credits(&self, track_id: &str) -> Result<Vec<Credit>> {
        let v = self
            .get_json(&format!(
                "https://spclient.wg.spotify.com/track-credits-view/v0/experimental/{track_id}/credits"
            ))
            .await?;
        Ok(parse_credits(&v))
    }

    /// Time-synced (or unsynced, all at 0) lyrics; empty when there are none.
    pub async fn lyrics(&self, track_id: &str) -> Result<Vec<LyricLine>> {
        let token = self.token().await?;
        let resp = self
            .http
            .get(format!(
                "https://spclient.wg.spotify.com/color-lyrics/v2/track/{track_id}?format=json&vocalRemoval=false&market=from_token"
            ))
            .bearer_auth(token)
            .header("app-platform", "WebPlayer")
            .send()
            .await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(Vec::new()); // no lyrics for this track
        }
        let status = resp.status();
        if !status.is_success() {
            return Err(anyhow!("lyrics -> {status}"));
        }
        let v: serde_json::Value = resp.json().await?;
        Ok(parse_lyrics(&v))
    }

    /// The artist's biography as plain text (empty when Spotify has none)
    /// and a portrait URL.
    pub async fn artist_about(&self, artist_id: &str) -> Result<About> {
        let session = self.session().await?;
        let uri = SpotifyUri::from_uri(&format!("spotify:artist:{artist_id}"))?;
        let artist = librespot_metadata::Artist::get(&session, &uri).await?;
        let bio = artist.biographies.0.iter().map(|b| b.text.as_str()).find(|t| !t.trim().is_empty()).unwrap_or("");
        let image = artist
            .biographies
            .0
            .iter()
            .flat_map(|b| b.portraits.0.iter())
            .chain(artist.portraits.0.iter())
            .max_by_key(|i| i.width)
            .map(|i| format!("https://i.scdn.co/image/{}", i.id.to_base16().unwrap_or_default()));
        Ok(About { bio: clean_bio(bio), image })
    }
}

#[derive(Clone, Debug, Default)]
pub struct About {
    pub bio: String,
    pub image: Option<String>,
}

struct FeedEntry {
    user_uri: String,
    track_uri: String,
    context_uri: Option<String>,
    playing: bool,
    timestamp: u64,
}

fn parse_feed(v: &serde_json::Value) -> Vec<FeedEntry> {
    let mut out = Vec::new();
    for e in v["entities"].as_array().into_iter().flatten() {
        let f = &e["followEntity"];
        let a = &f["activity"];
        let (Some(user), Some(track)) = (f["uri"].as_str(), a["entityUri"].as_str()) else { continue };
        if !track.starts_with("spotify:track:") {
            continue; // episodes etc.: not shown
        }
        let timestamp = a["timestamp"]
            .as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.timestamp_millis().max(0) as u64)
            .unwrap_or(0);
        out.push(FeedEntry {
            user_uri: user.to_string(),
            track_uri: track.to_string(),
            context_uri: a["contextUri"].as_str().map(str::to_string),
            playing: a["isPlaying"].as_bool().unwrap_or(false),
            timestamp,
        });
    }
    out
}

/// ~300 px cover from metadata images.
fn cover_url(images: &[librespot_metadata::image::Image]) -> Option<String> {
    images
        .iter()
        .min_by_key(|i| (i.width - 300).abs())
        .and_then(|i| i.id.to_base16().ok())
        .map(|hex| format!("https://i.scdn.co/image/{hex}"))
}

fn parse_lyrics(v: &serde_json::Value) -> Vec<LyricLine> {
    v["lyrics"]["lines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| {
            let words = l["words"].as_str()?.trim();
            (!words.is_empty() && words != "♪").then(|| LyricLine {
                start_ms: l["startTimeMs"].as_str().and_then(|t| t.parse().ok()).unwrap_or(0),
                words: words.to_string(),
            })
        })
        .collect()
}

fn parse_credits(v: &serde_json::Value) -> Vec<Credit> {
    let mut out: Vec<Credit> = Vec::new();
    for role in v["roleCredits"].as_array().into_iter().flatten() {
        let title = role["roleTitle"].as_str().unwrap_or_default();
        // "Performers" -> "Performer" when the artist carries no subrole.
        let fallback = title.strip_suffix('s').unwrap_or(title).to_string();
        for a in role["artists"].as_array().into_iter().flatten() {
            let Some(name) = a["name"].as_str() else { continue };
            let mut roles: Vec<String> = a["subroles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r.as_str())
                .map(title_case)
                .collect();
            if roles.is_empty() && !fallback.is_empty() {
                roles.push(fallback.clone());
            }
            let uri = a["uri"].as_str().filter(|u| u.starts_with("spotify:artist:")).map(str::to_string);
            match out.iter_mut().find(|c| c.name == name) {
                Some(c) => {
                    for r in roles {
                        if !c.roles.contains(&r) {
                            c.roles.push(r);
                        }
                    }
                    if c.artist_uri.is_none() {
                        c.artist_uri = uri;
                    }
                }
                None => out.push(Credit { name: name.to_string(), artist_uri: uri, roles }),
            }
        }
    }
    out
}

fn title_case(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Bios carry `<a href=…>` links and HTML entities; keep only the text.
pub fn clean_bio(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .trim()
        .to_string()
}

/// "now", "5 min", "3 hr", "2 d" since `timestamp_ms`.
pub fn ago(timestamp_ms: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mins = now.saturating_sub(timestamp_ms) / 60_000;
    match mins {
        0..=4 => "now".into(),
        5..=59 => format!("{mins} min"),
        60..=1439 => format!("{} hr", mins / 60),
        _ => format!("{} d", mins / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bio_strips_links_and_entities() {
        assert_eq!(
            clean_bio(r#"Formed by <a href="spotify:artist:x">Benny</a> &amp; Björn"#),
            "Formed by Benny & Björn"
        );
    }

    #[test]
    fn credits_group_roles_per_person() {
        let v = serde_json::json!({"roleCredits": [
            {"roleTitle": "Performers", "artists": [{"name": "ABBA", "uri": "spotify:artist:x", "subroles": ["main artist"]}]},
            {"roleTitle": "Writers", "artists": []},
            {"roleTitle": "Producers", "artists": [{"name": "ABBA"}, {"name": "Benny"}]},
        ]});
        let c = parse_credits(&v);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].roles, vec!["Main Artist", "Producer"]);
        assert_eq!(c[0].artist_uri.as_deref(), Some("spotify:artist:x"));
        assert_eq!(c[1].roles, vec!["Producer"]);
    }

    #[test]
    fn lyrics_skip_blank_lines() {
        let v = serde_json::json!({"lyrics": {"lines": [
            {"startTimeMs": "1000", "words": "Hello"}, {"startTimeMs": "2000", "words": "♪"}, {"startTimeMs": "3000", "words": ""}]}});
        let l = parse_lyrics(&v);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].start_ms, 1000);
    }

    #[test]
    fn feed_parses_playing_and_time() {
        let v = serde_json::json!({"entities": [
            {"followEntity": {"uri": "spotify:user:a", "activity": {"entityUri": "spotify:track:t",
                "contextUri": "spotify:album:c", "isPlaying": true, "timestamp": "2026-12-04T13:01:11.522Z"}}},
            {"followEntity": {"uri": "spotify:user:b", "activity": {"entityUri": "spotify:episode:e", "timestamp": "2026-12-04T13:01:11Z"}}},
        ]});
        let f = parse_feed(&v);
        assert_eq!(f.len(), 1);
        assert!(f[0].playing);
        assert_eq!(f[0].timestamp, 1796389271522);
        assert_eq!(f[0].context_uri.as_deref(), Some("spotify:album:c"));
    }

    #[test]
    fn friend_json_parses() {
        let v = serde_json::json!({"timestamp": 1, "user": {"uri": "spotify:user:a", "name": "A", "imageUrl": null},
            "track": {"uri": "spotify:track:t", "name": "T", "imageUrl": "u", "album": {"uri": "x", "name": "Al"},
            "artist": {"uri": "spotify:artist:r", "name": "R"}, "context": {"uri": "spotify:album:c", "name": "C", "index": 0}}});
        let f: Friend = serde_json::from_value(v).unwrap();
        assert_eq!(f.track.artist.name, "R");
    }
}

