//! What the public Web API doesn't offer: friend activity, song credits and
//! artist bios. These come from Spotify's own client endpoints, reached with a
//! login5 token from the saved playback login (the desktop client ID), the
//! same login librespot uses. Without that login these simply return errors.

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

#[derive(Clone, Debug)]
pub struct CreditRole {
    pub title: String,
    pub names: Vec<String>,
}

pub struct Social {
    http: reqwest::Client,
    session: Mutex<Option<Session>>,
}

impl Social {
    pub fn new(http: reqwest::Client) -> Self {
        Self { http, session: Mutex::new(None) }
    }

    /// A connected session from the cached playback credentials, made on first use.
    async fn session(&self) -> Result<Session> {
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

    async fn token(&self) -> Result<String> {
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

    /// What friends are listening to, most recent first.
    pub async fn friends(&self) -> Result<Vec<Friend>> {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            friends: Vec<Friend>,
        }
        let v = self.get_json("https://guc-spclient.spotify.com/presence-view/v1/buddylist").await?;
        let mut friends = serde_json::from_value::<Raw>(v)?.friends;
        friends.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        Ok(friends)
    }

    /// Performers, writers, producers… for a track.
    pub async fn credits(&self, track_id: &str) -> Result<Vec<CreditRole>> {
        let v = self
            .get_json(&format!(
                "https://spclient.wg.spotify.com/track-credits-view/v0/experimental/{track_id}/credits"
            ))
            .await?;
        Ok(parse_credits(&v))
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

fn parse_credits(v: &serde_json::Value) -> Vec<CreditRole> {
    let mut out = Vec::new();
    for role in v["roleCredits"].as_array().into_iter().flatten() {
        let title = role["roleTitle"].as_str().unwrap_or_default().to_string();
        let names: Vec<String> = role["artists"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a["name"].as_str().map(str::to_string))
            .collect();
        if !title.is_empty() && !names.is_empty() {
            out.push(CreditRole { title, names });
        }
    }
    out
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
    fn credits_skip_empty_roles() {
        let v = serde_json::json!({"roleCredits": [
            {"roleTitle": "Performers", "artists": [{"name": "ABBA"}]},
            {"roleTitle": "Writers", "artists": []},
        ]});
        let c = parse_credits(&v);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].names, vec!["ABBA"]);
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
