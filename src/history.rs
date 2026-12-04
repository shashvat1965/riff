//! Play history for the queue panel's "Recently played" tab.
//!
//! Two sources, merged: the Web API's recently-played list (only tracks
//! Spotify counted as played, and it lags) and Riff's own record of every
//! track that started playing here, kept in `data_dir()/play_history.json`
//! so a fresh play shows up at once and survives restarts.

use std::collections::HashSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::api::Track;

/// Spotify's tab shows the last 50.
pub const CAP: usize = 50;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Played {
    /// Unix milliseconds.
    pub at_ms: i64,
    pub track: Track,
}

/// Parse the Web API's `played_at` (RFC 3339) to unix milliseconds.
pub fn parse_played_at(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp_millis())
}

/// Newest first, at most `CAP`.
#[derive(Default)]
pub struct History {
    pub entries: Vec<Played>,
}

impl History {
    fn path() -> PathBuf {
        crate::auth::data_dir().join("play_history.json")
    }

    pub fn load() -> Self {
        let entries = std::fs::read(Self::path())
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<Played>>(&b).ok())
            .unwrap_or_default();
        History { entries }
    }

    pub fn save(&self) {
        let Ok(bytes) = serde_json::to_vec(&self.entries) else { return };
        let path = Self::path();
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }

    /// Note that `track` started playing at `at_ms`. Returns false when it is
    /// already the newest entry (a resume after pause), so callers skip a save.
    pub fn record(&mut self, track: &Track, at_ms: i64) -> bool {
        if self.entries.first().is_some_and(|p| p.track.uri == track.uri) {
            return false;
        }
        self.entries.retain(|p| p.track.uri != track.uri);
        self.entries.insert(0, Played { at_ms, track: track.clone() });
        self.entries.truncate(CAP);
        true
    }
}

/// Both lists merged newest first, one row per track (its latest play),
/// at most `CAP`.
pub fn merge(local: &[Played], server: &[Played]) -> Vec<Track> {
    let mut all: Vec<&Played> = local.iter().chain(server).collect();
    // Stable: on equal times the local entry (listed first) wins.
    all.sort_by(|a, b| b.at_ms.cmp(&a.at_ms));
    let mut seen = HashSet::new();
    all.into_iter()
        .filter(|p| seen.insert(p.track.uri.clone()))
        .take(CAP)
        .map(|p| p.track.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(uri: &str) -> Track {
        serde_json::from_value(serde_json::json!({
            "id": uri, "uri": uri, "name": uri, "duration_ms": 1, "artists": []
        }))
        .unwrap()
    }

    fn uris(v: &[Track]) -> Vec<&str> {
        v.iter().map(|t| t.uri.as_str()).collect()
    }

    #[test]
    fn record_moves_to_front_and_caps() {
        let mut h = History::default();
        assert!(h.record(&t("a"), 1));
        assert!(h.record(&t("b"), 2));
        assert!(!h.record(&t("b"), 3), "resume of the newest is not a new play");
        assert!(h.record(&t("a"), 4));
        assert_eq!(h.entries.iter().map(|p| p.track.uri.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        for i in 0..100 {
            h.record(&t(&format!("x{i}")), 10 + i);
        }
        assert_eq!(h.entries.len(), CAP);
        assert_eq!(h.entries[0].track.uri, "x99");
    }

    #[test]
    fn merge_sorts_by_time_and_dedupes() {
        let local = vec![Played { at_ms: 50, track: t("new") }, Played { at_ms: 20, track: t("both") }];
        let server = vec![
            Played { at_ms: 30, track: t("both") },
            Played { at_ms: 25, track: t("old") },
            Played { at_ms: 10, track: t("both") },
        ];
        assert_eq!(uris(&merge(&local, &server)), ["new", "both", "old"]);
        assert!(merge(&[], &[]).is_empty());
    }

    #[test]
    fn played_at_parses() {
        assert_eq!(parse_played_at("1970-01-01T00:00:01.500Z"), Some(1500));
        assert_eq!(parse_played_at("2024-05-01T10:00:00Z").map(|m| m > 0), Some(true));
        assert_eq!(parse_played_at("nope"), None);
    }
}
