//! "Recent searches": what you opened or played from search results, newest
//! first, shown under the focused, empty search field like Spotify's.
//! Kept on this Mac in `data_dir()/recent_searches.json`.

use serde::{Deserialize, Serialize};

use crate::api::Track;

/// At most this many are kept.
const CAP: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecentKind {
    Artist,
    Album,
    Playlist,
    Song,
    Podcast,
    Episode,
    Audiobook,
    Profile,
    Genre,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecentItem {
    /// `spotify:artist:...`, `spotify:page:...`: what the row opens.
    pub uri: String,
    pub kind: RecentKind,
    pub title: String,
    /// Spotify's second line: "Artist", "Album • The Strokes", "Song • ...".
    pub subtitle: String,
    pub image: Option<String>,
    #[serde(default)]
    pub explicit: bool,
    /// A song plays when clicked, so it is kept whole.
    #[serde(default)]
    pub track: Option<Track>,
}

impl RecentItem {
    pub fn round(&self) -> bool {
        matches!(self.kind, RecentKind::Artist | RecentKind::Profile)
    }

    pub fn song(t: &Track) -> Option<RecentItem> {
        Some(RecentItem {
            uri: t.uri.clone(),
            kind: if t.episode.is_some() { RecentKind::Episode } else { RecentKind::Song },
            title: t.name.clone(),
            subtitle: if t.episode.is_some() {
                format!("Episode • {}", t.artist_names())
            } else {
                format!("Song • {}", t.artist_names())
            },
            image: t.image(300),
            explicit: t.explicit,
            track: Some(t.clone()),
        })
    }
}

impl RecentItem {
    /// A search result card (artist, album, playlist, show, episode, profile, genre).
    pub fn tile(t: &crate::app::Tile) -> Option<RecentItem> {
        use crate::app::{Route, TileKind};
        let (uri, kind) = match &t.route {
            Route::Artist(id) => (format!("spotify:artist:{id}"), RecentKind::Artist),
            Route::Album(id) => (format!("spotify:album:{id}"), RecentKind::Album),
            Route::Playlist(id) => (format!("spotify:playlist:{id}"), RecentKind::Playlist),
            Route::Show(id) => (format!("spotify:show:{id}"), RecentKind::Podcast),
            Route::Episode(id) => (format!("spotify:episode:{id}"), RecentKind::Episode),
            Route::Browse(uri) if t.kind == TileKind::Profile || uri.starts_with("spotify:user:") => {
                (uri.clone(), RecentKind::Profile)
            }
            Route::Browse(uri) => (uri.clone(), RecentKind::Genre),
            _ => return None,
        };
        let subtitle = match kind {
            RecentKind::Artist => "Artist".to_string(),
            RecentKind::Profile => "Profile".to_string(),
            RecentKind::Genre => "Genre".to_string(),
            _ => t.subtitle.to_string(),
        };
        Some(RecentItem {
            uri,
            kind,
            title: t.title.to_string(),
            subtitle,
            image: t.image.clone(),
            explicit: false,
            track: None,
        })
    }

    /// Where clicking the row goes (songs play instead).
    pub fn route(&self) -> Option<crate::app::Route> {
        use crate::app::Route;
        let id = |p: &str| self.uri.strip_prefix(p).map(str::to_string);
        Some(match self.kind {
            RecentKind::Artist => Route::Artist(id("spotify:artist:")?),
            RecentKind::Album => Route::Album(id("spotify:album:")?),
            RecentKind::Playlist => Route::Playlist(id("spotify:playlist:")?),
            RecentKind::Podcast | RecentKind::Audiobook => Route::Show(id("spotify:show:")?),
            RecentKind::Episode => Route::Episode(id("spotify:episode:")?),
            RecentKind::Profile | RecentKind::Genre => Route::Browse(self.uri.clone()),
            RecentKind::Song => return None,
        })
    }
}

fn path() -> std::path::PathBuf {
    crate::auth::data_dir().join("recent_searches.json")
}

pub fn load() -> Vec<RecentItem> {
    std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(items: &[RecentItem]) {
    if let Ok(json) = serde_json::to_vec(items) {
        if let Err(e) = std::fs::write(path(), json) {
            log::warn!("recent searches: {e}");
        }
    }
}

/// Put `item` first, dropping an older copy of it.
pub fn push(items: &mut Vec<RecentItem>, item: RecentItem) {
    items.retain(|i| i.uri != item.uri);
    items.insert(0, item);
    items.truncate(CAP);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(uri: &str) -> RecentItem {
        RecentItem {
            uri: uri.into(),
            kind: RecentKind::Artist,
            title: uri.into(),
            subtitle: "Artist".into(),
            image: None,
            explicit: false,
            track: None,
        }
    }

    #[test]
    fn newest_first_without_duplicates() {
        let mut v = vec![item("a"), item("b")];
        push(&mut v, item("b"));
        push(&mut v, item("c"));
        assert_eq!(v.iter().map(|i| i.uri.as_str()).collect::<Vec<_>>(), ["c", "b", "a"]);
        for n in 0..60 {
            push(&mut v, item(&n.to_string()));
        }
        assert_eq!(v.len(), CAP);
    }
}
